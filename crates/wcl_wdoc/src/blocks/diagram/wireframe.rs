//! Wireframe UI mock-ups rendered as positioned diagram shapes.
//!
//! Wireframe widgets (`wf_window`, the `wf_browser`/`wf_phone`/`wf_tablet`
//! device frames, `wf_button`, `wf_panel`, the controls, and the
//! `wf_row`/`wf_column`/`wf_grid` layout containers) mock up an interface
//! from composable blocks. Each widget `extends SvgBlock`, so it is a **diagram
//! shape**: a legal child of any `diagram` / `container`, placed with `x`/`y`
//! (or anchors) and connectable by edges. Like `card` / `map`, the family is
//! `@native` (see [`crate::native`]) — [`render_wireframe_shape`] measures the
//! widget tree bottom-up and emits a single positioned SVG `<g>`, dispatched
//! from `render_shape` (and the same module sizes the widget for the diagram's
//! layout solvers via [`measured_size`] / [`wireframe_bbox`]).
//!
//! The renderer walks the **raw block tree**, reading fields directly, so
//! the family needs no `lower` at all. What a container holds is one of
//! three things ([`build_item`]): a `wf_*` widget, a component instance,
//! which is one widget made of the widgets in its body, or a kind of the
//! author's own that extends `Widget`, drawn by its `lower`. A widget's
//! size is its measured content, or the `width` / `height` it declares
//! when that is larger; [`layout`] arranges the widgets of a container.
//!
//! Theming follows the terminal pattern: neutral colours are the document's
//! resolved theme palette **roles** (`bg_alt` surface, `overlay` titlebar,
//! `bg_inset` controls, `border`, `fg`/`fg_muted` text, the site `accent` for
//! active states), baked into the SVG as concrete hex — so a wireframe reflects
//! the theme on any output (HTML or PDF) without `currentColor`. A widget's own
//! `class` `fill` / `stroke` paint shorthand overrides its box fill / border,
//! and a raw `color` declaration preserves its text-colour override.
//! The few glyphs (chevron, check, close ✕, dots) are native SVG shapes in
//! baked colours, and an icon is its pack's drawing inline in one, so
//! there's no icon-sprite dependency. Measurement is
//! theme-independent (the only `doc` use is `theme_of`, which feeds emission,
//! not size), so the layout/collect paths measure with no `doc` at all.

use std::collections::HashMap;

use wcl_lang::{Block, Document, EvalError, Value};

use crate::render::{
    ThemeRoles, escape_html, expand_container_children, field_bool, field_f64, field_i64, field_id,
    field_symbol, field_utf8, field_utf8_list, instance_body, is_instance, label_string,
    lower_placed_to_values, placed_children, placement, record_lower_error, resolve_roles,
    value_as_f64, value_as_str,
};
use crate::svg::{
    Collector, RenderCtx, build_metrics, effective_dims, placed_origin, placed_symbol,
    render_svg_variant, shape_id,
};

mod layout;

use layout::{Body, Fill, Flow, Width};

// ── Geometry (px, ported from the wdoc-wireframe CSS rem values) ─────

/// 0.9rem control text.
const FONT: f64 = 14.0; // 0.9rem control text
/// Titlebar / panel heading.
const TITLE_FONT: f64 = 15.0; // titlebar / panel heading
/// A text line's box height.
const LINE_H: f64 = 19.0; // a text line's box height
/// Window body padding (0.8rem).
const PAD: f64 = 13.0; // window body padding (0.8rem)
/// Panel body padding (0.6rem).
const PANEL_PAD: f64 = 10.0; // panel body padding (0.6rem)
/// Vertical gap between stacked widgets (0.6rem).
const GAP: f64 = 10.0; // vertical gap between stacked widgets (0.6rem)
/// Horizontal gap in a row (0.8rem).
const ROW_GAP: f64 = 13.0; // horizontal gap in a row (0.8rem)
/// Button / input / dropdown height.
const CTRL_H: f64 = 30.0; // button / input / dropdown height
/// Control horizontal padding.
const CTRL_PAD_X: f64 = 11.0; // control horizontal padding
/// Corner radius on rounded rectangles.
const RADIUS: f64 = 4.0;
/// Height of a window titlebar.
const TITLEBAR_H: f64 = 30.0;
/// Checkbox square (1rem).
const BOX: f64 = 16.0; // checkbox square (1rem)
/// Radio circle (1rem).
const DOT: f64 = 16.0; // radio circle (1rem)
/// Toggle track (2.2rem).
const TRACK_W: f64 = 35.0; // toggle track (2.2rem)
/// Toggle track (1.2rem).
const TRACK_H: f64 = 19.0; // toggle track (1.2rem)
/// Window min-width (16rem).
const WIN_MIN_W: f64 = 256.0; // window min-width (16rem)
/// Nominal icon size.
const ICON: f64 = 14.0;
/// Space between a button's icon and its caption.
const ICON_GAP: f64 = 6.0;
/// How much wider bold text runs than regular text.
const BOLD: f64 = 1.07;

// The placeholder footprint an EMPTY `wf_row`/`wf_column`/`wf_grid`
// occupies so it stays visible instead of collapsing to 0×0.
/// One placeholder slot.
const EMPTY_CELL_W: f64 = 72.0; // one placeholder slot
/// Height of that placeholder slot.
const EMPTY_CELL_H: f64 = 34.0;

// Device frames (browser / phone / tablet). Unlike the other widgets, these
// have a realistic *fixed* default size so content sizes inside them properly;
// an explicit `width`/`height` pins that axis, and height grows past the
// default if the content would otherwise overflow.
/// Phone portrait width.
const PHONE_W: f64 = 280.0; // phone portrait width
/// Phone portrait height (landscape swaps the two).
const PHONE_H: f64 = 580.0; // phone portrait height (landscape swaps the two)
/// Tablet portrait width.
const TABLET_W: f64 = 480.0; // tablet portrait width
/// Tablet portrait height (landscape swaps).
const TABLET_H: f64 = 640.0; // tablet portrait height (landscape swaps)
/// Browser frame width.
const BROWSER_W: f64 = 640.0; // browser frame width
/// Browser frame height.
const BROWSER_H: f64 = 440.0; // browser frame height
/// Frame thickness around the screen.
const DEVICE_BEZEL: f64 = 12.0; // frame thickness around the screen
/// Phone/tablet status bar height.
const STATUS_H: f64 = 26.0; // phone/tablet status bar height
/// Bottom reserve for the home-indicator pill.
const HOME_IND_H: f64 = 22.0; // bottom reserve for the home-indicator pill
/// Browser dots row + address bar.
const BROWSER_TOOLBAR_H: f64 = 62.0; // browser dots row + address bar

// Node-graph widget (boxes with ports, wired by links).
/// Node title band.
const NODE_HEADER_H: f64 = 26.0; // node title band
/// Height of one input/output port row.
const NODE_PORT_ROW_H: f64 = 22.0; // height of one input/output port row
/// Top/bottom padding of the port body.
const NODE_BODY_PAD_Y: f64 = 8.0; // top/bottom padding of the port body
/// Node horizontal padding (title + port labels).
const NODE_PAD_X: f64 = 12.0; // node horizontal padding (title + port labels)
/// Node minimum width.
const NODE_MIN_W: f64 = 92.0; // node minimum width
/// Port marker radius.
const NODE_PORT_R: f64 = 4.0; // port marker radius
/// Port label text.
const PORT_FONT: f64 = 12.0; // port label text
/// Gap between the input and output label columns.
const PORT_COL_GAP: f64 = 24.0; // gap between the input and output label columns
/// Space between auto-layout layers (room for links).
const GRAPH_LAYER_GAP: f64 = 64.0; // space between auto-layout layers (room for links)
/// Space between nodes within a layer.
const GRAPH_NODE_GAP: f64 = 28.0; // space between nodes within a layer
/// Padding around the whole graph.
const GRAPH_PAD: f64 = 8.0; // padding around the whole graph

/// Sans-serif font stack used for every label.
const SANS: &str = "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif";

// ── Public entry points ─────────────────────────────────────────────

/// Render a wireframe widget as a positioned SVG `<g>` inside a diagram —
/// the diagram-shape entry point, dispatched from `render_shape` (analogous
/// to `render_card`). `block` is a `wf_*` widget or an instance of a
/// component made of widgets. Neutral colours are baked from the resolved
/// UI/application theme — the current site's `ui_*` theme, overridden
/// per-element by the root widget's own `theme`/`accent`/`mode`.
pub(crate) fn render_wireframe_shape(
    block: &Block<'_>,
    ctx: RenderCtx<'_>,
    parent_w: f64,
    parent_h: f64,
) -> String {
    // Per-element override (root widget) layered over the site UI theme.
    let base = ctx.patterns.ui_theme();
    let theme = placed_symbol(block, "theme").unwrap_or(base.theme);
    let accent = placed_symbol(block, "accent").unwrap_or(base.accent);
    let mode = placed_symbol(block, "mode").unwrap_or(base.mode);
    let paint = Paint {
        ctx,
        roles: resolve_roles(ctx.doc, &theme, &accent, &mode),
    };
    let Some(w) = build_root(Some(ctx.doc), block) else {
        return String::new();
    };
    let (x, y) = placed_origin(block, w.size(), (parent_w, parent_h));
    let mut body = String::new();
    emit(&w, 0.0, 0.0, &paint, &mut body);
    format!("<g transform=\"translate({x:.2} {y:.2})\">{body}</g>")
}

/// The measured `(width, height)` of a wireframe widget — theme-free, because
/// a widget's size depends only on its text content + structure.
/// Used by the diagram layout solvers (`effective_dims`).
pub(crate) fn measured_size(block: &Block<'_>) -> (f64, f64) {
    build_root(None, block).map_or((1.0, 1.0), |w| w.size())
}

/// Record a wireframe for the diagram's collect pass: its box, and the place
/// of every widget inside it that has an id, so an edge can end at one.
/// Mirrors [`render_wireframe_shape`]'s geometry so edges and the viewBox
/// fit agree with what's drawn.
pub(crate) fn collect(
    block: &Block<'_>,
    origin: (f64, f64),
    parent: (f64, f64),
    out: &mut Collector,
) {
    let Some(w) = build_root(None, block) else {
        return;
    };
    let size = w.size();
    let (x, y) = placed_origin(block, size, parent);
    let (x, y) = (origin.0 + x, origin.1 + y);
    out.bboxes.push((x, y, size.0, size.1));
    collect_ids(&w, x, y, out);
}

/// Record the place of `w` and of the widgets in it under their ids.
fn collect_ids(w: &Widget<'_>, x: f64, y: f64, out: &mut Collector) {
    let (width, height) = w.size();
    // The outer block last: an instance's id is the one its caller sees.
    for block in w.blocks.iter() {
        if let Some(id) = shape_id(block) {
            out.positions
                .insert(id, build_metrics(block, (x, y, width, height)));
        }
    }
    if let Some((body, (bx, by, bw, bh))) = w.body() {
        for (item, (ix, iy)) in body.items.iter().zip(body.offsets(bw, bh)) {
            collect_ids(item, x + bx + ix, y + by + iy, out);
        }
    }
}

/// Is `kind` a wireframe widget block (and thus rendered by this module)?
pub(crate) fn is_wireframe_kind(kind: &str) -> bool {
    matches!(
        kind,
        "wf_window"
            | "wf_browser"
            | "wf_phone"
            | "wf_tablet"
            | "wf_panel"
            | "wf_button"
            | "wf_input"
            | "wf_dropdown"
            | "wf_checkbox"
            | "wf_radio"
            | "wf_toggle"
            | "wf_label"
            | "wf_icon"
            | "wf_divider"
            | "wf_row"
            | "wf_column"
            | "wf_grid"
            | "wf_node_graph"
    )
}

/// Is `block` of a kind the author declared as a `Widget`, with a `lower`
/// that draws it?
pub(crate) fn is_custom_widget(block: &Block<'_>) -> bool {
    !is_instance(block)
        && !is_wireframe_kind(block.kind())
        && block
            .schema()
            .is_some_and(|schema| schema.is_descendant_of("wdoc.Widget"))
}

// ── Model ───────────────────────────────────────────────────────────

#[derive(Default, Clone)]
/// Per-widget colour overrides read from the block's `theme` fields.
/// Each is `None` when the widget inherits the document's palette.
struct Theme {
    /// Background fill.
    bg: Option<String>,
    /// Text / foreground colour.
    fg: Option<String>,
    /// Border stroke colour.
    border: Option<String>,
}

/// What a widget is drawn with: the diagram's context, and the colours of
/// the theme the wireframe resolved.
struct Paint<'a> {
    /// The diagram pass this wireframe is part of.
    ctx: RenderCtx<'a>,
    /// The theme's colours.
    roles: ThemeRoles,
}

/// A measured widget: its kind-specific content, its laid-out `(w, h)`, and
/// whether it's disabled (dimmed). Children are measured before their parent,
/// so a container's size is known by the time it's built.
struct Widget<'a> {
    /// The blocks this widget stands for: its own, then the component
    /// instances whose whole body it is, inside out. Empty for the widgets
    /// the renderer makes up.
    blocks: Vec<Block<'a>>,
    /// Kind-specific content and children.
    kind: Kind<'a>,
    /// Width in px: measured, then set by the container.
    w: f64,
    /// Measured height in px.
    h: f64,
    /// The size the content needs, which no declared size goes under.
    content: (f64, f64),
    /// Whether the widget renders dimmed.
    disabled: bool,
    /// The width it takes from its container.
    fill: Fill,
}

/// A box as `(x, y, width, height)`.
type Rect = (f64, f64, f64, f64);

impl<'a> Widget<'a> {
    /// The drawn size, never empty.
    fn size(&self) -> (f64, f64) {
        (self.w.max(1.0), self.h.max(1.0))
    }

    /// The widgets inside, and the box they are laid out in, relative to
    /// this widget's corner.
    fn body(&self) -> Option<(&Body<'a>, Rect)> {
        let (body, left, top, bottom) = match &self.kind {
            Kind::Window { body, .. } => (body, PAD, TITLEBAR_H + PAD, PAD),
            Kind::Browser { body, .. } => (body, PAD, BROWSER_TOOLBAR_H + PAD, PAD),
            Kind::Device { body, .. } => (
                body,
                DEVICE_BEZEL + PAD,
                DEVICE_BEZEL + STATUS_H + PAD,
                PAD + HOME_IND_H + DEVICE_BEZEL,
            ),
            Kind::Panel { title, body, .. } => {
                (body, PANEL_PAD, PANEL_PAD + panel_head(title), PANEL_PAD)
            }
            Kind::Layout { body, chrome } => {
                let pad = if chrome.is_some() { PANEL_PAD } else { 0.0 };
                (body, pad, pad, pad)
            }
            _ => return None,
        };
        Some((
            body,
            (left, top, self.w - 2.0 * left, self.h - top - bottom),
        ))
    }

    /// Give the widget its final width, and lay its content out in it.
    fn set_width(&mut self, width: f64) {
        self.w = width;
        let Some((_, (_, _, inner, _))) = self.body() else {
            return;
        };
        match &mut self.kind {
            Kind::Window { body, .. }
            | Kind::Browser { body, .. }
            | Kind::Device { body, .. }
            | Kind::Panel { body, .. }
            | Kind::Layout { body, .. } => body.stretch(inner),
            _ => {}
        }
    }

    /// Lay the colours of an instance's `class` over the widget's own. A
    /// layout, which has none, gets a box around it.
    fn restyle(&mut self, over: Theme) {
        let theme = match &mut self.kind {
            Kind::Label { theme, .. }
            | Kind::Icon { theme, .. }
            | Kind::Divider { theme, .. }
            | Kind::Button { theme, .. }
            | Kind::Input { theme, .. }
            | Kind::Dropdown { theme, .. }
            | Kind::Checkbox { theme, .. }
            | Kind::Radio { theme, .. }
            | Kind::Toggle { theme, .. }
            | Kind::Window { theme, .. }
            | Kind::Browser { theme, .. }
            | Kind::Device { theme, .. }
            | Kind::Panel { theme, .. } => theme,
            Kind::Layout { chrome, .. } => {
                if chrome.is_none() {
                    if over.bg.is_none() && over.border.is_none() {
                        return;
                    }
                    for size in [
                        &mut self.w,
                        &mut self.h,
                        &mut self.content.0,
                        &mut self.content.1,
                    ] {
                        *size += 2.0 * PANEL_PAD;
                    }
                }
                chrome.get_or_insert_with(Theme::default)
            }
            Kind::NodeGraph { .. } | Kind::Custom | Kind::Blank => return,
        };
        theme.bg = over.bg.or(theme.bg.take());
        theme.fg = over.fg.or(theme.fg.take());
        theme.border = over.border.or(theme.border.take());
    }

    /// Apply the size a block declares: `width` and `height` are the least
    /// the widget takes, and `:fill` takes the width of the container. A
    /// component's caller applies one over the size its body declares.
    fn declare_size(&mut self, width: Width, height: Option<f64>) {
        match width {
            Width::Content => {}
            Width::AtLeast(px) => {
                self.w = self.content.0.max(px);
                self.fill = Fill::Content;
            }
            Width::Fill => self.fill = Fill::Available,
        }
        if let Some(px) = height {
            self.h = self.content.1.max(px);
        }
    }
}

/// What a widget is, and the content it carries. Sizes live on the
/// enclosing [`Widget`]; a variant holds only what emission needs.
enum Kind<'a> {
    /// A run of static text.
    Label {
        /// The rendered text.
        text: String,
        /// Whether the text is a heading.
        bold: bool,
        /// Whether the text is of secondary importance.
        muted: bool,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A glyph from an icon pack.
    Icon {
        /// The icon's `pack.name`.
        icon: String,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A horizontal rule.
    Divider {
        /// Whether it marks the current item of a set.
        active: bool,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A push button with a centred label.
    Button {
        /// The leading icon's `pack.name`.
        icon: Option<String>,
        /// The rendered text.
        text: String,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A single-line text field.
    Input {
        /// The rendered text.
        text: String,
        /// Whether `text` renders as placeholder rather than entered text.
        placeholder: bool,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A closed select control with a chevron.
    Dropdown {
        /// The rendered text.
        text: String,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A labelled checkbox.
    Checkbox {
        /// Text shown beside the control.
        label: String,
        /// Whether the control reads as checked / on.
        on: bool,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A labelled radio button.
    Radio {
        /// Text shown beside the control.
        label: String,
        /// Whether the control reads as checked / on.
        on: bool,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A labelled on/off switch.
    Toggle {
        /// Optional text shown beside the control.
        label: Option<String>,
        /// Whether the control reads as checked / on.
        on: bool,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// An application window: a titlebar over a body.
    Window {
        /// Text in the titlebar.
        title: String,
        /// Whether to draw the window control buttons.
        controls: bool,
        /// Children laid out inside.
        body: Body<'a>,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A web-browser frame: a toolbar (traffic-light dots + address bar) over a
    /// content area. The inline label is the address-bar URL.
    Browser {
        /// Text shown in the address bar.
        url: String,
        /// Children laid out inside.
        body: Body<'a>,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A phone / tablet frame: a bezel around a screen with a status bar and a
    /// home-indicator pill. `tablet` picks the larger frame + squarer corners
    /// (orientation only affects the measured size, not the emitted chrome).
    /// The inline label is an optional status-bar caption.
    Device {
        /// Larger frame with squarer corners when set.
        tablet: bool,
        /// Optional heading text.
        title: Option<String>,
        /// Children laid out inside.
        body: Body<'a>,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// A titled panel — a window without the titlebar chrome.
    Panel {
        /// Optional heading text.
        title: Option<String>,
        /// Children laid out inside.
        body: Body<'a>,
        /// Colour overrides for this widget.
        theme: Theme,
    },
    /// Widgets arranged with no frame around them: a `wf_row`, `wf_column`
    /// or `wf_grid`, or the body of a component instance.
    Layout {
        /// The widgets, and how they are arranged.
        body: Body<'a>,
        /// The colours of the box an instance's `class` draws around them.
        chrome: Option<Theme>,
    },
    /// A node-graph editor: boxes with labeled input/output ports, wired by
    /// links. Nodes carry their final laid-out `(x, y)` (auto-layout offset, or
    /// an explicit pin) so emission just draws; links are routed at emit time.
    NodeGraph {
        /// The graph nodes, already laid out.
        nodes: Vec<GNode>,
        /// Wires between node ports, routed at emit time.
        links: Vec<GLink>,
    },
    /// A widget of the author's own, drawn by its `lower`.
    Custom,
    /// Blank space: the footprint of a layout with nothing in it.
    Blank,
}

/// One node in a [`Kind::NodeGraph`]: a titled box with input ports down the
/// left edge and output ports down the right edge, placed at its laid-out
/// `(x, y)` in the graph's local space.
struct GNode {
    /// Text in the titlebar.
    title: String,
    /// Input port labels, top to bottom down the left edge.
    inputs: Vec<String>,
    /// Output port labels, top to bottom down the right edge.
    outputs: Vec<String>,
    /// Laid-out x position in the graph's local space.
    x: f64,
    /// Laid-out y position in the graph's local space.
    y: f64,
    /// Measured width in px.
    w: f64,
    /// Measured height in px.
    h: f64,
    /// Colour overrides for this widget.
    theme: Theme,
}

/// One link in a [`Kind::NodeGraph`], from a source node's output port to a
/// destination node's input port (both stored as resolved indices).
struct GLink {
    /// Index of the source node.
    src: usize,
    /// Index into the source node's outputs.
    src_port: usize,
    /// Index of the destination node.
    dst: usize,
    /// Index into the destination node's inputs.
    dst_port: usize,
    /// Optional text shown beside the control.
    label: Option<String>,
}

// ── Build (read fields + measure, bottom-up) ─────────────────────────

/// Read the root widget of a wireframe and lay it out. `doc` is `None` on
/// the measure-only path, since a size does not depend on the theme.
fn build_root<'a>(doc: Option<&Document>, block: &Block<'a>) -> Option<Widget<'a>> {
    let mut w = build_item(doc, block)?;
    w.set_width(w.w);
    Some(w)
}

/// Read one item of a container: a `wf_*` widget, a component instance, or
/// a widget of the author's own. `None` for an instance with nothing in
/// it, and for a block that is no widget, which is the build's error.
fn build_item<'a>(doc: Option<&Document>, block: &Block<'a>) -> Option<Widget<'a>> {
    if let Some(body) = instance_body(block) {
        return build_instance(doc, block, body);
    }
    if is_wireframe_kind(block.kind()) {
        return build(doc, block);
    }
    if is_custom_widget(block) {
        let (w, h) = effective_dims(block);
        let mut widget = sized(Kind::Custom, w, h);
        widget.disabled = field_bool(block, "disabled").unwrap_or(false);
        let width = block.field("width").and_then(|f| f.value().ok());
        if matches!(width, Some(Value::Symbol(_))) {
            widget.declare_size(Width::read(block, width), None);
        }
        widget.blocks.push(block.clone());
        return Some(widget);
    }
    record_lower_error(
        block,
        EvalError::user_error(
            format!(
                "`{}` can't go inside a wireframe widget; what can is a `wf_*` widget, a \
                 component made of them, or a kind of your own that extends `Widget`",
                block.kind()
            ),
            block.span(),
        ),
    );
    None
}

/// Read a component instance: the widget its body is, or the widgets of its
/// body stacked in a column. The fields its caller placed it with apply to
/// the whole.
fn build_instance<'a>(
    doc: Option<&Document>,
    instance: &Block<'a>,
    body: Vec<Block<'a>>,
) -> Option<Widget<'a>> {
    let mut items: Vec<Widget<'a>> = body.iter().filter_map(|b| build_item(doc, b)).collect();
    let classes: Vec<String> = match placement(instance, "class") {
        Some(Value::List(names)) => names.iter().filter_map(value_as_str).collect(),
        _ => Vec::new(),
    };
    // A class can put a box around the widgets, which is part of the size,
    // so the measure-only path reads it too.
    let theme = theme_of(instance.doc(), &classes);
    let mut widget = match items.len() {
        0 => return None,
        1 => items.remove(0),
        _ => {
            let body = Body::new(items, Flow::Column);
            let (w, h) = body.natural();
            let fill = if body.is_elastic() {
                Fill::Available
            } else {
                Fill::Content
            };
            let mut group = sized(Kind::Layout { body, chrome: None }, w, h);
            group.fill = fill;
            group
        }
    };
    widget.restyle(theme);
    widget.disabled |= matches!(placement(instance, "disabled"), Some(Value::Bool(true)));
    widget.declare_size(
        Width::read(instance, placement(instance, "width")),
        placement(instance, "height").and_then(value_as_f64),
    );
    widget.blocks.push(instance.clone());
    Some(widget)
}

/// Read one wireframe block into a measured widget tree. Children are
/// built first, so a container knows its size by the time it is built.
/// `None` for a layout whose loops and conditions all came to nothing.
fn build<'a>(doc: Option<&Document>, block: &Block<'a>) -> Option<Widget<'a>> {
    // A field that fails to evaluate reads as one that is not there, so it
    // is reported here.
    let label_error = block.labels().err();
    let field_errors = block.fields().filter_map(|f| f.value().err().cloned());
    for error in label_error.into_iter().chain(field_errors) {
        record_lower_error(block, error);
    }
    let mut widget = measure(doc, block)?;
    widget.disabled = field_bool(block, "disabled").unwrap_or(false);
    // The devices read their own sizes: one pins the frame.
    if !matches!(widget.kind, Kind::Browser { .. } | Kind::Device { .. }) {
        let width = Width::read(block, block.field("width").and_then(|f| f.value().ok()));
        widget.declare_size(width, field_f64(block, "height"));
    } else if field_symbol(block, "width").as_deref() == Some("fill") {
        widget.fill = Fill::Available;
    }
    widget.blocks.push(block.clone());
    Some(widget)
}

/// [`build`] from the content alone, without the fields every widget has.
fn measure<'a>(doc: Option<&Document>, block: &Block<'a>) -> Option<Widget<'a>> {
    // Theme feeds emission, not size — the measure-only path passes `None`.
    let theme = doc
        .map(|d| theme_of(d, &field_utf8_list(block, "class")))
        .unwrap_or_default();
    let kind = block.kind();
    let widget = match kind {
        "wf_label" => {
            let text = label_string(block).unwrap_or_default();
            let bold = field_bool(block, "bold").unwrap_or(false);
            sized(
                Kind::Label {
                    text: text.clone(),
                    bold,
                    muted: field_bool(block, "muted").unwrap_or(false),
                    theme,
                },
                text_w(&text, FONT) * if bold { BOLD } else { 1.0 } + 2.0,
                LINE_H,
            )
        }
        "wf_button" => {
            let text = label_string(block).unwrap_or_default();
            let icon = field_utf8(block, "icon");
            let w = button_content_w(&text, icon.is_some()) + 2.0 * CTRL_PAD_X;
            sized(Kind::Button { icon, text, theme }, w, CTRL_H)
        }
        "wf_icon" => {
            let icon = label_string(block).unwrap_or_default();
            let size = field_f64(block, "size").unwrap_or(ICON + 2.0);
            sized(Kind::Icon { icon, theme }, size, size)
        }
        "wf_divider" => {
            let active = field_bool(block, "active").unwrap_or(false);
            let mut rule = sized(Kind::Divider { active, theme }, 0.0, 2.0);
            rule.fill = Fill::Column;
            rule
        }
        "wf_input" => {
            let value = field_utf8(block, "value");
            let placeholder = value.is_none();
            let text = value.or_else(|| label_string(block)).unwrap_or_default();
            let content = text_w(&text, FONT) + 2.0 * CTRL_PAD_X;
            let mut input = sized(
                Kind::Input {
                    text,
                    placeholder,
                    theme,
                },
                content.max(130.0),
                CTRL_H,
            );
            input.content.0 = content;
            input
        }
        "wf_dropdown" => {
            let text = label_string(block).unwrap_or_default();
            let content = text_w(&text, FONT) + 2.0 * CTRL_PAD_X + ICON + 8.0;
            let mut dropdown = sized(Kind::Dropdown { text, theme }, content.max(130.0), CTRL_H);
            dropdown.content.0 = content;
            dropdown
        }
        "wf_checkbox" => {
            let label = label_string(block).unwrap_or_default();
            let on = field_bool(block, "checked").unwrap_or(false);
            let w = BOX + 7.0 + text_w(&label, FONT);
            sized(Kind::Checkbox { label, on, theme }, w, LINE_H.max(BOX))
        }
        "wf_radio" => {
            let label = label_string(block).unwrap_or_default();
            let on = field_bool(block, "selected").unwrap_or(false);
            let w = DOT + 7.0 + text_w(&label, FONT);
            sized(Kind::Radio { label, on, theme }, w, LINE_H.max(DOT))
        }
        "wf_toggle" => {
            let label = label_string(block);
            let on = field_bool(block, "on").unwrap_or(false);
            let lw = label.as_deref().map_or(0.0, |l| 7.0 + text_w(l, FONT));
            sized(
                Kind::Toggle { label, on, theme },
                TRACK_W + lw,
                LINE_H.max(TRACK_H),
            )
        }
        "wf_window" => {
            let title = label_string(block).unwrap_or_default();
            let controls = field_bool(block, "controls").unwrap_or(true);
            let body = Body::of(block, child_widgets(doc, block), Flow::Column);
            let (bw, bh) = body.natural();
            let ctrl_w = if controls { 56.0 } else { 0.0 };
            let head_w = text_w(&title, TITLE_FONT) + 16.0 + ctrl_w;
            let w = (bw + 2.0 * PAD).max(head_w + 2.0 * PAD).max(WIN_MIN_W);
            let h = TITLEBAR_H + 2.0 * PAD + bh;
            sized(
                Kind::Window {
                    title,
                    controls,
                    body,
                    theme,
                },
                w,
                h,
            )
        }
        "wf_browser" => {
            let url = label_string(block).unwrap_or_default();
            let body = Body::of(block, child_widgets(doc, block), Flow::Column);
            let (_, bh) = body.natural();
            let (w, h) = browser_size(bh, field_f64(block, "width"), field_f64(block, "height"));
            sized(Kind::Browser { url, body, theme }, w, h)
        }
        "wf_phone" | "wf_tablet" => {
            let tablet = kind == "wf_tablet";
            let landscape = field_symbol(block, "orientation").as_deref() == Some("landscape");
            let title = label_string(block);
            let body = Body::of(block, child_widgets(doc, block), Flow::Column);
            let (_, bh) = body.natural();
            let (w, h) = device_size(
                tablet,
                landscape,
                bh,
                field_f64(block, "width"),
                field_f64(block, "height"),
            );
            sized(
                Kind::Device {
                    tablet,
                    title,
                    body,
                    theme,
                },
                w,
                h,
            )
        }
        "wf_panel" => {
            let title = field_utf8(block, "title");
            let body = Body::of(block, child_widgets(doc, block), Flow::Column);
            let (bw, bh) = body.natural();
            let head_h = panel_head(&title);
            let head_w = title.as_deref().map_or(0.0, |t| text_w(t, FONT) + 12.0);
            let w = bw.max(head_w) + 2.0 * PANEL_PAD;
            let h = head_h + bh + 2.0 * PANEL_PAD;
            sized(Kind::Panel { title, body, theme }, w, h)
        }
        "wf_row" => return build_layout(doc, block, Flow::Row),
        "wf_column" => return build_layout(doc, block, Flow::Column),
        "wf_grid" => {
            // Fallback mirrors the schema default (`columns = 2` in
            // wireframe.wcl) — the raw-block walk doesn't see schema defaults.
            let cols = field_i64(block, "columns").unwrap_or(2).max(1) as usize;
            return build_layout(doc, block, Flow::Grid(cols));
        }
        "wf_node_graph" => build_node_graph(doc, block),
        other => unreachable!("`{other}` is not a wireframe widget"),
    };
    Some(widget)
}

/// Build a `wf_row`, `wf_column` or `wf_grid`.
///
/// One written with nothing in it keeps a small placeholder footprint (two
/// slots) instead of collapsing to 0×0, so the drawn box matches the
/// measured one everywhere. One whose loops and conditions generated
/// nothing is left out.
fn build_layout<'a>(doc: Option<&Document>, block: &Block<'a>, flow: Flow) -> Option<Widget<'a>> {
    let items = child_widgets(doc, block);
    if items.is_empty() {
        let (across, down) = match flow {
            Flow::Row => (2, 1),
            Flow::Column => (1, 2),
            Flow::Grid(cols) => (cols, 2),
        };
        let gap = if flow == Flow::Row { ROW_GAP } else { GAP };
        return block.blocks().next().is_none().then(|| {
            sized(
                Kind::Blank,
                EMPTY_CELL_W * across as f64 + gap * (across - 1) as f64,
                EMPTY_CELL_H * down as f64 + GAP * (down - 1) as f64,
            )
        });
    }
    let body = Body::of(block, items, flow);
    let (w, h) = body.natural();
    let fill = if body.is_elastic() {
        Fill::Available
    } else {
        Fill::Content
    };
    let mut layout = sized(Kind::Layout { body, chrome: None }, w, h);
    layout.fill = fill;
    Some(layout)
}

// ── Node graph ───────────────────────────────────────────────────────

/// Build a `wf_node_graph`: read its `wf_node` / `wf_link` children directly
/// (like `node_table` reads `node_row`s), measure each node, place them with
/// the shared layered solver — a node's explicit `x`/`y` overrides its
/// auto-layout offset — and size the widget to the node bounding box.
fn build_node_graph<'a>(doc: Option<&Document>, block: &Block<'a>) -> Widget<'a> {
    let dir = field_symbol(block, "direction")
        .and_then(|s| crate::blocks::diagram::layout::layered::Direction::from_symbol(&s))
        .unwrap_or(crate::blocks::diagram::layout::layered::Direction::LeftToRight);

    // Collect nodes (measured) and the link references, in source order.
    let mut nodes: Vec<GNode> = Vec::new();
    let mut id_to_idx: HashMap<String, usize> = HashMap::new();
    let mut pins: Vec<(Option<f64>, Option<f64>)> = Vec::new();
    let mut raw_links: Vec<(String, String, Option<String>)> = Vec::new();
    for child in expand_container_children(block) {
        match child.kind() {
            "wf_node" => {
                let title = label_string(&child).unwrap_or_default();
                let inputs = field_utf8_list(&child, "inputs");
                let outputs = field_utf8_list(&child, "outputs");
                let theme = doc
                    .map(|d| theme_of(d, &field_utf8_list(&child, "class")))
                    .unwrap_or_default();
                let (w, h) = node_size(&title, &inputs, &outputs);
                if let Some(id) = field_id(&child, "id") {
                    id_to_idx.insert(id, nodes.len());
                }
                pins.push((field_f64(&child, "x"), field_f64(&child, "y")));
                nodes.push(GNode {
                    title,
                    inputs,
                    outputs,
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                    theme,
                });
            }
            "wf_link" => {
                let from = field_utf8(&child, "from")
                    .or_else(|| label_string(&child))
                    .unwrap_or_default();
                let to = field_utf8(&child, "to").unwrap_or_default();
                let label = field_utf8(&child, "label");
                raw_links.push((from, to, label));
            }
            _ => {}
        }
    }

    // Resolve link endpoints to (node, port) indices; drop unresolvable ones.
    let mut links: Vec<GLink> = Vec::new();
    for (from, to, label) in raw_links {
        let (Some((src, src_port)), Some((dst, dst_port))) = (
            resolve_port(&from, &nodes, &id_to_idx, true),
            resolve_port(&to, &nodes, &id_to_idx, false),
        ) else {
            continue;
        };
        links.push(GLink {
            src,
            src_port,
            dst,
            dst_port,
            label,
        });
    }

    if nodes.is_empty() {
        return sized(Kind::NodeGraph { nodes, links }, 1.0, 1.0);
    }

    // Auto-layout from the link graph (node index doubles as the layout id, so
    // a node needs no user `id` to be positioned), then pin explicit x/y.
    let lnodes: Vec<crate::blocks::diagram::layout::layered::Node> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| crate::blocks::diagram::layout::layered::Node {
            id: Some(i.to_string()),
            size: (n.w, n.h),
        })
        .collect();
    let ledges: Vec<(String, String)> = links
        .iter()
        .map(|l| (l.src.to_string(), l.dst.to_string()))
        .collect();
    let offsets = crate::blocks::diagram::layout::layered::assign_layered_offsets(
        &lnodes,
        &ledges,
        dir,
        GRAPH_LAYER_GAP,
        GRAPH_NODE_GAP,
    );
    for (i, n) in nodes.iter_mut().enumerate() {
        n.x = pins[i].0.unwrap_or(offsets[i].0);
        n.y = pins[i].1.unwrap_or(offsets[i].1);
    }

    // Normalise so the content starts at GRAPH_PAD, and size to the bbox.
    let min_x = nodes.iter().map(|n| n.x).fold(f64::MAX, f64::min);
    let min_y = nodes.iter().map(|n| n.y).fold(f64::MAX, f64::min);
    for n in nodes.iter_mut() {
        n.x += GRAPH_PAD - min_x;
        n.y += GRAPH_PAD - min_y;
    }
    let w = nodes.iter().map(|n| n.x + n.w).fold(0.0, f64::max) + GRAPH_PAD;
    let h = nodes.iter().map(|n| n.y + n.h).fold(0.0, f64::max) + GRAPH_PAD;
    sized(Kind::NodeGraph { nodes, links }, w, h)
}

/// The measured `(width, height)` of a node box: a title band over a body of
/// `max(inputs, outputs)` port rows, wide enough for the title and both label
/// columns.
fn node_size(title: &str, inputs: &[String], outputs: &[String]) -> (f64, f64) {
    let rows = inputs.len().max(outputs.len());
    let h = NODE_HEADER_H + rows as f64 * NODE_PORT_ROW_H + 2.0 * NODE_BODY_PAD_Y;
    let title_w = text_w(title, FONT) + 2.0 * NODE_PAD_X;
    let max_in = inputs
        .iter()
        .map(|s| text_w(s, PORT_FONT))
        .fold(0.0, f64::max);
    let max_out = outputs
        .iter()
        .map(|s| text_w(s, PORT_FONT))
        .fold(0.0, f64::max);
    let ports_w = NODE_PAD_X + max_in + PORT_COL_GAP + max_out + NODE_PAD_X;
    (title_w.max(ports_w).max(NODE_MIN_W), h)
}

/// Resolve a link endpoint `"node"` / `"node.port"` to `(node_idx, port_idx)`.
/// `is_output` picks the source's output ports vs the destination's inputs. A
/// bare node name (or empty port) targets the first port; a named port matches
/// by label (case-insensitive), falling back to the sole port if there's one.
/// Returns `None` when the node name is unknown or the port can't be resolved.
fn resolve_port(
    reference: &str,
    nodes: &[GNode],
    id_to_idx: &HashMap<String, usize>,
    is_output: bool,
) -> Option<(usize, usize)> {
    let (node_name, port_name) = match reference.split_once('.') {
        Some((n, p)) => (n.trim(), Some(p.trim())),
        None => (reference.trim(), None),
    };
    let idx = *id_to_idx.get(node_name)?;
    let ports = if is_output {
        &nodes[idx].outputs
    } else {
        &nodes[idx].inputs
    };
    let port = match port_name {
        Some(p) if !p.is_empty() => ports
            .iter()
            .position(|x| x.eq_ignore_ascii_case(p))
            .or(if ports.len() == 1 { Some(0) } else { None })?,
        _ => 0,
    };
    Some((idx, port))
}

/// The `(x, y)` of a node's port marker in the graph's local space — on the
/// right edge for an output, the left edge for an input, centred on the port's
/// row. A node with no declared ports on that side anchors at the edge midpoint.
fn port_point(n: &GNode, idx: usize, is_output: bool) -> (f64, f64) {
    let ports = if is_output { &n.outputs } else { &n.inputs };
    let px = if is_output { n.x + n.w } else { n.x };
    let py = if ports.is_empty() {
        n.y + n.h / 2.0
    } else {
        let i = idx.min(ports.len() - 1) as f64;
        n.y + NODE_HEADER_H + NODE_BODY_PAD_Y + (i + 0.5) * NODE_PORT_ROW_H
    };
    (px, py)
}

/// Assemble a widget from its kind and its measured size.
fn sized(kind: Kind<'_>, w: f64, h: f64) -> Widget<'_> {
    Widget {
        blocks: Vec::new(),
        kind,
        w,
        h,
        content: (w, h),
        disabled: false,
        fill: Fill::Content,
    }
}

/// The widgets a container holds, in source order, with its loops and
/// conditions resolved; see [`build_item`].
fn child_widgets<'a>(doc: Option<&Document>, block: &Block<'a>) -> Vec<Widget<'a>> {
    placed_children(block)
        .iter()
        .filter_map(|b| build_item(doc, b))
        .collect()
}

/// The height a panel's caption takes.
fn panel_head(title: &Option<String>) -> f64 {
    if title.is_some() { LINE_H + 4.0 } else { 0.0 }
}

/// The width of a button's icon and caption together.
fn button_content_w(text: &str, icon: bool) -> f64 {
    let icon_w = match (icon, text.is_empty()) {
        (false, _) => 0.0,
        (true, true) => ICON,
        (true, false) => ICON + ICON_GAP,
    };
    text_w(text, FONT) + icon_w
}

// ── Container sizing ─────────────────────────────────────────────────

/// A browser frame's `(w, h)`: an explicit `width`/`height` pins that axis,
/// otherwise the default, with the height growing past it to fit `content_h`
/// so the content never clips.
fn browser_size(content_h: f64, width: Option<f64>, height: Option<f64>) -> (f64, f64) {
    let needed = BROWSER_TOOLBAR_H + PAD + content_h + PAD;
    (
        width.unwrap_or(BROWSER_W),
        height.unwrap_or(BROWSER_H.max(needed)),
    )
}

/// A phone/tablet frame's `(w, h)`. Portrait is the default; `landscape` swaps
/// the two axes. As with [`browser_size`], an explicit `width`/`height` pins
/// that axis and the height grows to fit `content_h`.
fn device_size(
    tablet: bool,
    landscape: bool,
    content_h: f64,
    width: Option<f64>,
    height: Option<f64>,
) -> (f64, f64) {
    let (base_w, base_h) = if tablet {
        (TABLET_W, TABLET_H)
    } else {
        (PHONE_W, PHONE_H)
    };
    let (default_w, default_h) = if landscape {
        (base_h, base_w)
    } else {
        (base_w, base_h)
    };
    let needed = DEVICE_BEZEL + STATUS_H + PAD + content_h + PAD + HOME_IND_H + DEVICE_BEZEL;
    (
        width.unwrap_or(default_w),
        height.unwrap_or(default_h.max(needed)),
    )
}

// ── Emission ─────────────────────────────────────────────────────────

/// Emit a widget's SVG at absolute top-left `(x, y)`. Neutral colours come
/// from the resolved theme `roles`; a widget's own `class` (`theme`) overrides
/// box fill / text colour / border.
fn emit(w: &Widget<'_>, x: f64, y: f64, paint: &Paint<'_>, out: &mut String) {
    let roles = &paint.roles;
    if w.disabled {
        out.push_str("<g opacity=\"0.45\">");
    }
    match &w.kind {
        Kind::Blank => {}
        Kind::Icon { icon, theme } => {
            let color = theme.fg.as_deref().unwrap_or(&roles.fg_muted);
            emit_icon(out, icon, (x, y, w.w.min(w.h)), color, paint);
        }
        Kind::Divider { active, theme } => {
            let color = match (&theme.border, active) {
                (Some(own), _) => own,
                (None, true) => &roles.accent,
                (None, false) => &roles.border,
            };
            let width = if *active { 2.0 } else { 1.0 };
            let mid = y + w.h / 2.0;
            polyline(out, &[(x, mid), (x + w.w, mid)], color, width);
        }
        Kind::Custom => {
            let block = w.blocks.first().expect("a custom widget has its block");
            let ctx = paint.ctx;
            let shapes: String = lower_placed_to_values(ctx.doc, block, (w.w, w.h))
                .unwrap_or_default()
                .iter()
                .map(|v| render_svg_variant(ctx.doc, v, w.w, w.h, 0, Some(ctx.patterns)))
                .collect();
            out.push_str(&format!(
                "<g transform=\"translate({x:.2} {y:.2})\">{shapes}</g>"
            ));
        }
        Kind::Label {
            text,
            bold,
            muted,
            theme,
        } => {
            let color = match (&theme.fg, muted) {
                (Some(own), _) => own,
                (None, true) => &roles.fg_muted,
                (None, false) => &roles.fg,
            };
            let weight = if *bold { " font-weight=\"600\"" } else { "" };
            if *bold && !text.is_empty() {
                out.push_str(&format!("<g{weight}>"));
            }
            emit_text(
                out,
                x + 1.0,
                baseline(y, LINE_H),
                "start",
                FONT,
                false,
                color,
                None,
                text,
            );
            if *bold && !text.is_empty() {
                out.push_str("</g>");
            }
        }
        Kind::Button { icon, text, theme } => {
            let fill = theme.bg.as_deref().unwrap_or(&roles.overlay);
            rect(out, x, y, w.w, w.h, RADIUS, fill, border(theme, roles));
            let color = fg_of(theme, roles);
            // The icon and the caption are centred as one.
            let mut center = x + w.w / 2.0;
            if let Some(icon) = icon {
                let left = center - button_content_w(text, true) / 2.0;
                let top = y + (w.h - ICON) / 2.0;
                emit_icon(out, icon, (left, top, ICON), color, paint);
                center += (ICON + ICON_GAP) / 2.0;
            }
            emit_text(
                out,
                center,
                baseline(y, w.h),
                "middle",
                FONT,
                false,
                color,
                None,
                text,
            );
        }
        Kind::Input {
            text,
            placeholder,
            theme,
        } => {
            let fill = theme.bg.as_deref().unwrap_or(&roles.bg_inset);
            rect(out, x, y, w.w, w.h, RADIUS, fill, border(theme, roles));
            // Placeholder text is muted + italic; a filled value uses the fg.
            let color = if *placeholder {
                &roles.fg_muted
            } else {
                fg_of(theme, roles)
            };
            emit_text(
                out,
                x + CTRL_PAD_X,
                baseline(y, CTRL_H),
                "start",
                FONT,
                *placeholder,
                color,
                None,
                text,
            );
        }
        Kind::Dropdown { text, theme } => {
            let fill = theme.bg.as_deref().unwrap_or(&roles.bg_inset);
            rect(out, x, y, w.w, w.h, RADIUS, fill, border(theme, roles));
            emit_text(
                out,
                x + CTRL_PAD_X,
                baseline(y, CTRL_H),
                "start",
                FONT,
                false,
                fg_of(theme, roles),
                None,
                text,
            );
            // Down chevron, drawn natively (no icon sprite).
            let cx0 = x + w.w - CTRL_PAD_X - ICON;
            let iy = y + (CTRL_H - ICON) / 2.0;
            polyline(
                out,
                &[
                    (cx0 + 0.2 * ICON, iy + 0.40 * ICON),
                    (cx0 + 0.5 * ICON, iy + 0.64 * ICON),
                    (cx0 + 0.8 * ICON, iy + 0.40 * ICON),
                ],
                &roles.fg_muted,
                1.5,
            );
        }
        Kind::Checkbox { label, on, theme } => {
            let by = y + (w.h - BOX) / 2.0;
            let fill = if *on { &roles.accent } else { &roles.bg_inset };
            rect(out, x, by, BOX, BOX, 3.0, fill, &roles.border);
            if *on {
                // A check mark, drawn natively in the page bg so it reads on
                // the accent fill.
                polyline(
                    out,
                    &[
                        (x + 0.26 * BOX, by + 0.52 * BOX),
                        (x + 0.44 * BOX, by + 0.70 * BOX),
                        (x + 0.74 * BOX, by + 0.32 * BOX),
                    ],
                    &roles.bg,
                    1.8,
                );
            }
            emit_text(
                out,
                x + BOX + 7.0,
                baseline(y, w.h),
                "start",
                FONT,
                false,
                fg_of(theme, roles),
                None,
                label,
            );
        }
        Kind::Radio { label, on, theme } => {
            let cx = x + DOT / 2.0;
            let cy = y + w.h / 2.0;
            circle(out, cx, cy, DOT / 2.0, &roles.bg_inset, &roles.border);
            if *on {
                circle(out, cx, cy, DOT / 2.0 - 3.0, &roles.accent, "none");
            }
            emit_text(
                out,
                x + DOT + 7.0,
                baseline(y, w.h),
                "start",
                FONT,
                false,
                fg_of(theme, roles),
                None,
                label,
            );
        }
        Kind::Toggle { label, on, theme } => {
            let ty = y + (w.h - TRACK_H) / 2.0;
            let fill = if *on { &roles.accent } else { &roles.bg_inset };
            rect(
                out,
                x,
                ty,
                TRACK_W,
                TRACK_H,
                TRACK_H / 2.0,
                fill,
                border(theme, roles),
            );
            let r = (TRACK_H - 2.0) / 2.0;
            let kx = if *on {
                x + TRACK_W - 1.0 - r
            } else {
                x + 1.0 + r
            };
            circle(out, kx, ty + TRACK_H / 2.0, r, &roles.fg, "none");
            if let Some(l) = label {
                emit_text(
                    out,
                    x + TRACK_W + 7.0,
                    baseline(y, w.h),
                    "start",
                    FONT,
                    false,
                    fg_of(theme, roles),
                    None,
                    l,
                );
            }
        }
        Kind::Window {
            title,
            controls,
            theme,
            ..
        } => {
            let bg = theme.bg.as_deref().unwrap_or(&roles.bg_alt);
            rect(out, x, y, w.w, w.h, 6.0, bg, border(theme, roles));
            // Titlebar.
            out.push_str(&format!(
                "<path d=\"M{x:.2} {ty:.2} v{rad} a6 6 0 0 1 6 -6 h{hw:.2} a6 6 0 0 1 6 6 v{rest:.2} h-{tw:.2} z\" fill=\"{tbar}\"/>",
                ty = y + TITLEBAR_H,
                rad = -(TITLEBAR_H - 6.0),
                hw = w.w - 12.0,
                rest = TITLEBAR_H - 6.0,
                tw = w.w,
                tbar = roles.overlay,
            ));
            emit_text(
                out,
                x + PAD,
                baseline(y, TITLEBAR_H),
                "start",
                TITLE_FONT,
                false,
                fg_of(theme, roles),
                None,
                title,
            );
            if *controls {
                emit_window_controls(out, x + w.w, y, roles);
            }
        }
        Kind::Browser { url, theme, .. } => {
            let bg = theme.bg.as_deref().unwrap_or(&roles.bg_alt);
            rect(out, x, y, w.w, w.h, 8.0, bg, border(theme, roles));
            // Toolbar strip with rounded top corners (same path trick as the
            // window titlebar, radius 8).
            out.push_str(&format!(
                "<path d=\"M{x:.2} {ty:.2} v{rad:.2} a8 8 0 0 1 8 -8 h{hw:.2} a8 8 0 0 1 8 8 v{rest:.2} h-{tw:.2} z\" fill=\"{tbar}\"/>",
                ty = y + BROWSER_TOOLBAR_H,
                rad = -(BROWSER_TOOLBAR_H - 8.0),
                hw = w.w - 16.0,
                rest = BROWSER_TOOLBAR_H - 8.0,
                tw = w.w,
                tbar = roles.overlay,
            ));
            // Three traffic-light dots, top-right of the toolbar (rightmost
            // dot pinned to the right inset, the rest stepping left).
            for i in 0..3 {
                let dx = x + w.w - PAD - 5.0 - (2 - i) as f64 * 13.0;
                circle(out, dx, y + 16.0, 4.0, "none", &roles.fg_muted);
            }
            // Address-bar pill below the dots, showing the URL.
            let bar_y = y + 30.0;
            let bar_h = 22.0;
            let fill = theme.bg.as_deref().unwrap_or(&roles.bg_inset);
            rect(
                out,
                x + PAD,
                bar_y,
                w.w - 2.0 * PAD,
                bar_h,
                bar_h / 2.0,
                fill,
                &roles.border,
            );
            emit_text(
                out,
                x + PAD + 12.0,
                baseline(bar_y, bar_h),
                "start",
                FONT,
                false,
                &roles.fg_muted,
                None,
                url,
            );
        }
        Kind::Device {
            tablet,
            title,
            theme,
            ..
        } => {
            let radius = if *tablet { 22.0 } else { 30.0 };
            let frame = theme.bg.as_deref().unwrap_or(&roles.bg_alt);
            // Outer bezel frame.
            rect(out, x, y, w.w, w.h, radius, frame, border(theme, roles));
            // Inner screen.
            let sx = x + DEVICE_BEZEL;
            let sy = y + DEVICE_BEZEL;
            let sw = w.w - 2.0 * DEVICE_BEZEL;
            let sh = w.h - 2.0 * DEVICE_BEZEL;
            rect(
                out,
                sx,
                sy,
                sw,
                sh,
                (radius - 8.0).max(4.0),
                &roles.bg,
                "none",
            );
            // Status bar: a centred notch (phone) / camera dot (tablet), an
            // optional title on the left, and a battery glyph on the right.
            if *tablet {
                circle(
                    out,
                    x + w.w / 2.0,
                    sy + STATUS_H / 2.0,
                    3.0,
                    "none",
                    &roles.fg_muted,
                );
            } else {
                let notch_w = 90.0_f64.min(sw - 24.0);
                rect(
                    out,
                    x + w.w / 2.0 - notch_w / 2.0,
                    sy + 6.0,
                    notch_w,
                    7.0,
                    3.5,
                    &roles.overlay,
                    "none",
                );
            }
            if let Some(t) = title {
                emit_text(
                    out,
                    sx + PAD,
                    baseline(sy, STATUS_H),
                    "start",
                    FONT,
                    false,
                    &roles.fg_muted,
                    None,
                    t,
                );
            }
            // Battery glyph, right-aligned in the status bar.
            let by = sy + (STATUS_H - 11.0) / 2.0;
            let bx = x + w.w - DEVICE_BEZEL - PAD - 22.0;
            rect(out, bx, by, 20.0, 11.0, 2.5, "none", &roles.fg_muted);
            rect(
                out,
                bx + 2.0,
                by + 2.0,
                12.0,
                7.0,
                1.0,
                &roles.fg_muted,
                "none",
            );
            rect(
                out,
                bx + 20.0,
                by + 3.5,
                2.0,
                4.0,
                1.0,
                &roles.fg_muted,
                "none",
            );
            // Home-indicator pill near the bottom of the screen.
            let pill_w = (sw * 0.34).min(150.0);
            rect(
                out,
                x + w.w / 2.0 - pill_w / 2.0,
                y + w.h - DEVICE_BEZEL - 12.0,
                pill_w,
                5.0,
                2.5,
                &roles.fg_muted,
                "none",
            );
        }
        Kind::Panel { title, theme, .. } => {
            rect(
                out,
                x,
                y,
                w.w,
                w.h,
                RADIUS + 1.0,
                "none",
                border(theme, roles),
            );
            if let Some(t) = title {
                emit_text(
                    out,
                    x + PANEL_PAD,
                    baseline(y + PANEL_PAD, LINE_H),
                    "start",
                    FONT,
                    false,
                    &roles.fg_muted,
                    None,
                    t,
                );
            }
        }
        Kind::Layout { chrome, .. } => {
            if let Some(theme) = chrome {
                let fill = theme.bg.as_deref().unwrap_or("none");
                rect(out, x, y, w.w, w.h, RADIUS, fill, border(theme, roles));
            }
        }
        Kind::NodeGraph { nodes, links } => emit_node_graph(nodes, links, x, y, w, paint, out),
    }
    if let Some((body, (bx, by, bw, bh))) = w.body() {
        for (item, (ix, iy)) in body.items.iter().zip(body.offsets(bw, bh)) {
            emit(item, x + bx + ix, y + by + iy, paint, out);
        }
    }
    if w.disabled {
        out.push_str("</g>");
    }
}

/// Emit a node graph: route every link under the nodes (so the wires sit
/// behind the boxes), then draw the node boxes with their ports on top.
#[allow(clippy::too_many_arguments)] // the shared `emit` parameters plus this widget's own nodes and links
fn emit_node_graph(
    nodes: &[GNode],
    links: &[GLink],
    ox: f64,
    oy: f64,
    w: &Widget<'_>,
    paint: &Paint<'_>,
    out: &mut String,
) {
    let roles = &paint.roles;
    // Node boxes as routing obstacles in absolute (emitted) coordinates.
    let obstacles: Vec<crate::blocks::diagram::layout::routing::Obstacle> = nodes
        .iter()
        .map(|n| crate::blocks::diagram::layout::routing::Obstacle {
            x: ox + n.x,
            y: oy + n.y,
            w: n.w,
            h: n.h,
        })
        .collect();
    let viewport = (ox + w.w, oy + w.h);
    for l in links {
        let (sx, sy) = port_point(&nodes[l.src], l.src_port, true);
        let (dx, dy) = port_point(&nodes[l.dst], l.dst_port, false);
        let src = (ox + sx, oy + sy);
        let dst = (ox + dx, oy + dy);
        // Route around every node except the two this link connects.
        let obs: Vec<crate::blocks::diagram::layout::routing::Obstacle> = obstacles
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != l.src && *i != l.dst)
            .map(|(_, o)| *o)
            .collect();
        let pts = crate::blocks::diagram::layout::routing::route_elbow(
            src,
            crate::blocks::diagram::layout::routing::Side::East,
            dst,
            crate::blocks::diagram::layout::routing::Side::West,
            &obs,
            &[],
            viewport,
            paint.ctx.patterns.warnings(),
        )
        .unwrap_or_else(|| vec![src, dst]);
        polyline(out, &pts, &roles.fg_muted, 1.5);
        if let Some(label) = &l.label {
            let mid = pts.len() / 2;
            let (lx, ly) = pts[mid];
            emit_text(
                out,
                lx,
                ly - 4.0,
                "middle",
                PORT_FONT,
                false,
                &roles.fg_muted,
                None,
                label,
            );
        }
    }
    for n in nodes {
        emit_node(out, ox, oy, n, roles);
    }
}

/// Draw one node box: a body rect, a title band + separator, and the input /
/// output port markers with their labels.
fn emit_node(out: &mut String, ox: f64, oy: f64, n: &GNode, roles: &ThemeRoles) {
    let x = ox + n.x;
    let y = oy + n.y;
    let brd = border(&n.theme, roles);
    let body_fill = n.theme.bg.as_deref().unwrap_or(&roles.bg_alt);
    rect(out, x, y, n.w, n.h, RADIUS, body_fill, brd);
    // Title band + separator under it.
    rect(
        out,
        x,
        y,
        n.w,
        NODE_HEADER_H,
        RADIUS,
        &roles.overlay,
        "none",
    );
    let sy = y + NODE_HEADER_H;
    polyline(out, &[(x, sy), (x + n.w, sy)], brd, 1.0);
    emit_text(
        out,
        x + NODE_PAD_X,
        baseline(y, NODE_HEADER_H),
        "start",
        FONT,
        false,
        fg_of(&n.theme, roles),
        None,
        &n.title,
    );
    // Ports: inputs down the left edge, outputs down the right edge.
    let fg = fg_of(&n.theme, roles);
    let row_y = |i: usize| y + NODE_HEADER_H + NODE_BODY_PAD_Y + (i as f64 + 0.5) * NODE_PORT_ROW_H;
    for (i, label) in n.inputs.iter().enumerate() {
        let py = row_y(i);
        circle(out, x, py, NODE_PORT_R, &roles.accent, brd);
        emit_text(
            out,
            x + NODE_PAD_X,
            py + PORT_FONT * 0.34,
            "start",
            PORT_FONT,
            false,
            fg,
            None,
            label,
        );
    }
    for (j, label) in n.outputs.iter().enumerate() {
        let py = row_y(j);
        circle(out, x + n.w, py, NODE_PORT_R, &roles.accent, brd);
        emit_text(
            out,
            x + n.w - NODE_PAD_X,
            py + PORT_FONT * 0.34,
            "end",
            PORT_FONT,
            false,
            fg,
            None,
            label,
        );
    }
}

/// Draw the icon `name` (`pack.name`) as a square at `(x, y, size)`. A name
/// no pack has draws nothing and warns.
fn emit_icon(
    out: &mut String,
    name: &str,
    (x, y, size): (f64, f64, f64),
    color: &str,
    paint: &Paint<'_>,
) {
    match paint.ctx.icons.inline_glyph(name, (x, y, size), color) {
        Some(glyph) => out.push_str(&glyph),
        None => paint.ctx.patterns.warnings().record(format!(
            "wireframe icon `{name}` is in no icon pack; write it as `pack.name`, as in \
             `lucide.check`"
        )),
    }
}

/// Titlebar dots + close `✕`, right-aligned at `right_x`.
fn emit_window_controls(out: &mut String, right_x: f64, y: f64, roles: &ThemeRoles) {
    let cy = y + TITLEBAR_H / 2.0;
    let s = 4.0;
    let cx = right_x - PAD - s;
    let muted = &roles.fg_muted;
    out.push_str(&format!(
        "<g stroke=\"{muted}\" stroke-width=\"1.5\" stroke-linecap=\"round\">\
         <line x1=\"{:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\"/>\
         <line x1=\"{:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\"/></g>",
        cx - s,
        cy - s,
        cx + s,
        cy + s,
        cx - s,
        cy + s,
        cx + s,
        cy - s,
    ));
    // Two outline dots left of the close glyph.
    for i in 0..2 {
        let dx = cx - 4.0 * s - (1 - i) as f64 * 13.0;
        out.push_str(&format!(
            "<circle cx=\"{dx:.2}\" cy=\"{cy:.2}\" r=\"4\" fill=\"none\" stroke=\"{muted}\"/>",
        ));
    }
}

// ── Primitive emitters ───────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
/// Append an SVG `<rect>`, omitting the stroke attribute entirely when
/// `stroke` is `"none"`.
fn rect(out: &mut String, x: f64, y: f64, w: f64, h: f64, rx: f64, fill: &str, stroke: &str) {
    let stroke_attr = if stroke == "none" {
        String::new()
    } else {
        format!(" stroke=\"{stroke}\" stroke-width=\"1\"")
    };
    out.push_str(&format!(
        "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\" rx=\"{rx}\" fill=\"{fill}\"{stroke_attr}/>",
    ));
}

/// Append an SVG `<circle>`, with the same stroke handling as [`rect`].
fn circle(out: &mut String, cx: f64, cy: f64, r: f64, fill: &str, stroke: &str) {
    let stroke_attr = if stroke == "none" {
        String::new()
    } else {
        format!(" stroke=\"{stroke}\" stroke-width=\"1\"")
    };
    out.push_str(&format!(
        "<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{r:.2}\" fill=\"{fill}\"{stroke_attr}/>",
    ));
}

/// A stroked, unfilled open polyline (the chevron / check glyphs).
fn polyline(out: &mut String, points: &[(f64, f64)], stroke: &str, width: f64) {
    let pts = points
        .iter()
        .map(|(x, y)| format!("{x:.2},{y:.2}"))
        .collect::<Vec<_>>()
        .join(" ");
    out.push_str(&format!(
        "<polyline points=\"{pts}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"{width}\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
    ));
}

#[allow(clippy::too_many_arguments)]
/// Append an SVG `<text>` element, escaping the body and applying the
/// font, fill and anchor the caller asks for.
fn emit_text(
    out: &mut String,
    x: f64,
    y: f64,
    anchor: &str,
    font: f64,
    italic: bool,
    fill: &str,
    opacity: Option<f64>,
    text: &str,
) {
    if text.is_empty() {
        return;
    }
    let style = if italic { " font-style=\"italic\"" } else { "" };
    let op = opacity
        .map(|o| format!(" fill-opacity=\"{o}\""))
        .unwrap_or_default();
    out.push_str(&format!(
        "<text x=\"{x:.2}\" y=\"{y:.2}\" text-anchor=\"{anchor}\" font-family=\"{SANS}\" \
         font-size=\"{font}\" fill=\"{fill}\"{op}{style}>{}</text>",
        escape_html(text),
    ));
}

/// The text baseline for a glyph vertically centred in a box of height `h`
/// whose top is at `top`.
fn baseline(top: f64, h: f64) -> f64 {
    top + h / 2.0 + FONT * 0.34
}

// ── Theme + colour helpers ───────────────────────────────────────────

/// A widget's baked theme from its `class` list (first class that sets each
/// field wins). Empty when no class supplies an override.
///
/// The colours are author text baked straight into SVG attributes, so each
/// is escaped here: a `"` in a class colour must not close the attribute.
fn theme_of(doc: &Document, classes: &[String]) -> Theme {
    let attr = |v: Option<String>| v.map(|v| escape_html(&v));
    Theme {
        bg: attr(class_field(doc, classes, "fill")),
        fg: attr(class_field(doc, classes, "color")),
        border: attr(class_field(doc, classes, "stroke")),
    }
}

/// The first referenced `class` block that sets `field`, returned verbatim.
fn class_field(doc: &Document, classes: &[String], field: &str) -> Option<String> {
    for name in classes {
        if let Some(b) = doc
            .blocks()
            .find(|b| b.kind() == "class" && label_string(b).as_deref() == Some(name))
        {
            // A wireframe bakes the colour rather than carrying the class
            // into its SVG, so the class lint hears it from here.
            crate::css_lint::record_structural_use(name);
            if let Some(v) = field_utf8(&b, field) {
                return Some(v);
            }
        }
    }
    None
}

/// The text fill for a widget — its class's `color`, else the
/// theme's `fg` role.
fn fg_of<'a>(theme: &'a Theme, roles: &'a ThemeRoles) -> &'a str {
    theme.fg.as_deref().unwrap_or(&roles.fg)
}

/// A box border colour: the class `stroke` if set, else the theme's
/// `border` role.
fn border<'a>(theme: &'a Theme, roles: &'a ThemeRoles) -> &'a str {
    theme.border.as_deref().unwrap_or(&roles.border)
}

/// A rough average glyph advance (in em) so box sizing fits mock-up text
/// without a font system. Overestimates slightly so boxes never clip.
fn char_em(c: char) -> f64 {
    match c {
        'i' | 'l' | 'j' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | '`' => 0.30,
        'f' | 't' | 'r' | '(' | ')' | '[' | ']' | ' ' => 0.36,
        'm' | 'w' | 'M' | 'W' | '@' => 0.85,
        'A'..='Z' | '0'..='9' => 0.62,
        _ => 0.52,
    }
}

/// Estimate a string's rendered width. Approximate by design — the
/// SVG has no font metrics, and layout only needs to be close enough
/// that labels do not overlap.
fn text_w(s: &str, font_px: f64) -> f64 {
    s.chars().map(char_em).sum::<f64>() * font_px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_w_positive_and_monotonic() {
        assert!(text_w("a", FONT) > 0.0);
        assert!(text_w("aa", FONT) > text_w("a", FONT));
        assert!(text_w("", FONT) == 0.0);
    }

    #[test]
    fn device_defaults_and_orientation() {
        // Small content → the default fixed phone frame, portrait.
        assert_eq!(
            device_size(false, false, 40.0, None, None),
            (PHONE_W, PHONE_H)
        );
        // Landscape swaps the two axes.
        assert_eq!(
            device_size(false, true, 40.0, None, None),
            (PHONE_H, PHONE_W)
        );
        // Tablet uses the larger default frame.
        assert_eq!(
            device_size(true, false, 40.0, None, None),
            (TABLET_W, TABLET_H)
        );
    }

    #[test]
    fn device_height_grows_past_default_to_fit_content() {
        // Content taller than the screen makes the frame grow (never clips),
        // while the width stays at the fixed device default.
        let (w, h) = device_size(false, false, 2000.0, None, None);
        assert_eq!(w, PHONE_W);
        assert!(
            h > PHONE_H,
            "phone height should grow past {PHONE_H}, got {h}"
        );
    }

    #[test]
    fn device_explicit_dims_pin_each_axis() {
        // An explicit width/height pins that axis independently.
        assert_eq!(
            device_size(false, false, 40.0, Some(360.0), None),
            (360.0, PHONE_H)
        );
        assert_eq!(
            device_size(false, false, 40.0, None, Some(900.0)),
            (PHONE_W, 900.0)
        );
    }

    #[test]
    fn browser_defaults_and_growth() {
        assert_eq!(browser_size(40.0, None, None), (BROWSER_W, BROWSER_H));
        let (w, h) = browser_size(2000.0, None, None);
        assert_eq!(w, BROWSER_W);
        assert!(
            h > BROWSER_H,
            "browser height should grow past {BROWSER_H}, got {h}"
        );
        // Explicit height pins the axis.
        assert_eq!(browser_size(40.0, None, Some(300.0)), (BROWSER_W, 300.0));
    }

    fn gnode(inputs: &[&str], outputs: &[&str]) -> GNode {
        GNode {
            title: "n".into(),
            inputs: inputs.iter().map(|s| s.to_string()).collect(),
            outputs: outputs.iter().map(|s| s.to_string()).collect(),
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 80.0,
            theme: Theme::default(),
        }
    }

    #[test]
    fn node_size_positive_and_grows_with_content() {
        let (w0, h0) = node_size("A", &[], &[]);
        assert!(w0 >= NODE_MIN_W && h0 > NODE_HEADER_H);
        // A longer title widens the box.
        let (w1, _) = node_size("A considerably longer node title", &[], &[]);
        assert!(w1 > w0);
        // Ports add body height; more rows make it taller still.
        let (_, h1) = node_size("A", &["in".into()], &["out".into()]);
        let (_, h2) = node_size("A", &["a".into(), "b".into()], &["c".into()]);
        assert!(h1 > h0 && h2 > h1);
    }

    #[test]
    fn resolve_port_named_bare_and_unknown() {
        let nodes = vec![
            gnode(&["A", "B"], &["RGB", "Alpha"]),
            gnode(&["Color"], &[]),
        ];
        let map = HashMap::from([("tex".to_string(), 0), ("out".to_string(), 1)]);
        // Named output port, matched case-insensitively.
        assert_eq!(resolve_port("tex.alpha", &nodes, &map, true), Some((0, 1)));
        // Named input port.
        assert_eq!(resolve_port("tex.B", &nodes, &map, false), Some((0, 1)));
        // A bare node name targets its first port.
        assert_eq!(resolve_port("tex", &nodes, &map, true), Some((0, 0)));
        // Single-port node: an unmatched port name falls back to the sole port.
        assert_eq!(
            resolve_port("out.whatever", &nodes, &map, false),
            Some((1, 0))
        );
        // Unknown node, and an unknown port on a multi-port node, both drop.
        assert_eq!(resolve_port("nope.x", &nodes, &map, true), None);
        assert_eq!(resolve_port("tex.zzz", &nodes, &map, true), None);
    }

    #[test]
    fn port_point_sits_on_correct_edge() {
        let mut n = gnode(&["A", "B"], &["Out"]);
        n.x = 10.0;
        n.y = 20.0;
        // Inputs hug the left edge, outputs the right edge, below the header.
        assert_eq!(port_point(&n, 0, false).0, 10.0);
        assert_eq!(port_point(&n, 0, true).0, 110.0);
        assert!(port_point(&n, 0, false).1 > n.y + NODE_HEADER_H);
        // A side with no declared ports anchors at the edge's vertical middle.
        let mut m = gnode(&[], &[]);
        m.h = 80.0;
        assert_eq!(port_point(&m, 0, false).1, 40.0);
    }
}
