//! A component instance as a diagram shape.
//!
//! An instance is one item when its caller treats it as one — it has an
//! `id`, a position or any other of the fields every instance takes — or
//! when its body is a set of wireframe widgets, which stack as they do in
//! a frame. An instance that is neither stands for the shapes of its body,
//! which join the diagram as if they were written there.

use wcl_lang::{Block, Value};

use crate::blocks::diagram::wireframe;
use crate::render::{
    PLACEMENT_FIELDS, classes_attr_from_names, instance_body, is_instance, placed_children,
    placement, record_lower_error, value_as_f64, value_as_str,
};

use super::*;

/// The shapes of a diagram or container: its children with every loop and
/// condition resolved, and every instance either whole or replaced by its
/// shapes, as the module says.
pub(crate) fn diagram_children<'a>(block: &Block<'a>) -> Vec<Block<'a>> {
    shapes_of(placed_children(block))
}

/// [`diagram_children`] over children already collected.
fn shapes_of<'a>(children: Vec<Block<'a>>) -> Vec<Block<'a>> {
    let mut out = Vec::new();
    for child in children {
        match instance_body(&child) {
            None => out.push(child),
            Some(body) if body.is_empty() => {}
            Some(body) if is_placed(&child) || (body.len() > 1 && is_stack(&body)) => {
                out.push(child)
            }
            Some(body) => out.extend(shapes_of(body)),
        }
    }
    out
}

/// Whether the caller gave the instance a field that needs it to be one
/// item.
fn is_placed(instance: &Block<'_>) -> bool {
    PLACEMENT_FIELDS
        .iter()
        .any(|name| placement(instance, name).is_some())
}

/// Whether an instance's body draws as wireframe widgets: every block in it
/// is one, and they need no positions of their own.
fn is_stack(body: &[Block<'_>]) -> bool {
    let positioned = |b: &Block<'_>| {
        [
            "x",
            "y",
            "anchor_left",
            "anchor_right",
            "anchor_top",
            "anchor_bottom",
        ]
        .iter()
        .any(|name| {
            if is_instance(b) {
                placement(b, name).is_some()
            } else {
                b.field(name).is_some()
            }
        })
    };
    body.iter().all(is_widget) && (body.len() == 1 || !body.iter().any(positioned))
}

/// Whether `block` is a wireframe widget: a built-in one, a kind of the
/// author's own that extends `Widget`, or an instance of a component made
/// of widgets.
fn is_widget(block: &Block<'_>) -> bool {
    match instance_body(block) {
        Some(body) => !body.is_empty() && body.iter().all(is_widget),
        None => wireframe::is_wireframe_kind(block.kind()) || wireframe::is_custom_widget(block),
    }
}

/// Whether the wireframe renderer draws this shape as one widget tree.
pub(crate) fn draws_as_wireframe(block: &Block<'_>) -> bool {
    match instance_body(block) {
        Some(body) => !body.is_empty() && is_stack(&body),
        None => wireframe::is_wireframe_kind(block.kind()),
    }
}

/// The value a shape gives a field that places it. An instance answers
/// with what its caller wrote, or, when its body is a single shape, with
/// what that shape says.
fn placed_value(block: &Block<'_>, name: &str) -> Option<Value> {
    let Some(body) = instance_body(block) else {
        return block.field(name)?.value().ok().cloned();
    };
    placement(block, name)
        .cloned()
        .or_else(|| match body.as_slice() {
            [only] => placed_value(only, name),
            _ => None,
        })
}

/// [`placed_value`] as a number. A written shape falls back to its
/// schema's default.
fn placed_f64(block: &Block<'_>, name: &str) -> Option<f64> {
    if is_instance(block) {
        value_as_f64(&placed_value(block, name)?)
    } else {
        field_f64(block, name)
    }
}

/// The id edges and boundaries name a shape by.
pub(crate) fn shape_id(block: &Block<'_>) -> Option<String> {
    if is_instance(block) {
        value_as_str(&placed_value(block, "id")?)
    } else {
        field_id(block, "id")
    }
}

/// A shape's symbol-valued field, as [`placed_value`] reads it.
pub(crate) fn placed_symbol(block: &Block<'_>, name: &str) -> Option<String> {
    match placed_value(block, name)? {
        Value::Symbol(s) => Some(s),
        _ => None,
    }
}

/// The sides a shape's `connect_points` lists; `None` when it has none.
pub(crate) fn placed_sides(block: &Block<'_>) -> Option<Vec<String>> {
    if !is_instance(block) {
        return field_symbol_list_opt(block, "connect_points");
    }
    match placed_value(block, "connect_points")? {
        Value::List(items) => Some(items.iter().filter_map(value_as_str).collect()),
        _ => None,
    }
}

/// Where the top-left corner of a shape of size `size` sits in its parent:
/// `x` and `y`, or the anchors against the parent's edges.
pub(crate) fn placed_origin(block: &Block<'_>, size: (f64, f64), parent: (f64, f64)) -> (f64, f64) {
    let axis = |pos: &str, near: &str, far: &str, size: f64, parent: f64| {
        placed_f64(block, near)
            .or_else(|| placed_f64(block, far).map(|far| parent - far - size))
            .or_else(|| placed_f64(block, pos))
            .unwrap_or(0.0)
    };
    (
        axis("x", "anchor_left", "anchor_right", size.0, parent.0),
        axis("y", "anchor_top", "anchor_bottom", size.1, parent.1),
    )
}

/// The size an instance of ordinary shapes needs: from its own origin to
/// the far corner of its shapes.
pub(crate) fn instance_extent(block: &Block<'_>) -> (f64, f64) {
    let mut extent = (0.0_f64, 0.0_f64);
    for shape in shapes_of(instance_body(block).unwrap_or_default()) {
        let (x, y, w, h) = match shape.kind() {
            "label" | "line" | "boundary" => continue,
            _ if is_instance(&shape) => {
                let size = effective_dims(&shape);
                let (x, y) = placed_origin(&shape, size, (0.0, 0.0));
                (x, y, size.0, size.1)
            }
            kind => match resolve_shape_bbox(&shape, kind, 0.0, 0.0) {
                Some(bbox) if matches!(kind, "circle" | "polygon") => bbox,
                _ => {
                    let (x, y, _, _) = resolve_rect_box(&shape, 0.0, 0.0);
                    let (w, h) = effective_dims(&shape);
                    (x, y, w, h)
                }
            },
        };
        extent.0 = extent.0.max(x + w);
        extent.1 = extent.1.max(y + h);
    }
    extent
}

/// Draw an instance of ordinary shapes as a group at its origin.
pub(crate) fn render_instance_shapes(
    block: &Block<'_>,
    parent: (f64, f64),
    ctx: RenderCtx<'_>,
) -> String {
    for name in ["width", "height"] {
        if placement(block, name).is_some() {
            record_lower_error(
                block,
                wcl_lang::EvalError::user_error(
                    format!(
                        "`{name}` has no effect on `{}`, whose shapes have sizes of their own; \
                         declare `slot {name}` in the component and use it there",
                        block.kind()
                    ),
                    block.span(),
                ),
            );
        }
    }
    let (x, y) = placed_origin(block, instance_extent(block), parent);
    let classes: Vec<String> = match placement(block, "class") {
        Some(Value::List(items)) => items.iter().filter_map(value_as_str).collect(),
        _ => Vec::new(),
    };
    let mut out = format!("<g{}", classes_attr_from_names(&classes));
    append_attr(&mut out, "id", shape_id(block).as_deref());
    if matches!(placement(block, "disabled"), Some(Value::Bool(true))) {
        out.push_str(" opacity=\"0.45\"");
    }
    let shapes: String = shapes_of(instance_body(block).unwrap_or_default())
        .iter()
        .filter_map(|shape| render_shape(shape, parent.0, parent.1, ctx))
        .collect();
    out.push_str(&format!(" transform=\"translate({x} {y})\">{shapes}</g>"));
    out
}

/// Record where the shapes of an instance land, and return the box around
/// them.
pub(crate) fn collect_instance_shapes(
    block: &Block<'_>,
    origin: (f64, f64),
    parent: (f64, f64),
    cctx: CollectCtx<'_>,
    out: &mut Collector,
) -> Option<(f64, f64, f64, f64)> {
    let (x, y) = placed_origin(block, instance_extent(block), parent);
    let first = out.bboxes.len();
    for shape in shapes_of(instance_body(block).unwrap_or_default()) {
        collect_shape_positions(
            &shape,
            origin.0 + x,
            origin.1 + y,
            parent.0,
            parent.1,
            cctx,
            out,
        );
    }
    out.bboxes[first..].iter().copied().reduce(|a, b| {
        let (left, top) = (a.0.min(b.0), a.1.min(b.1));
        let right = (a.0 + a.2).max(b.0 + b.2);
        let bottom = (a.1 + a.3).max(b.1 + b.3);
        (left, top, right - left, bottom - top)
    })
}
