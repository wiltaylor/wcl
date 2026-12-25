//! Body expansion for loops, conditions and components, shared by the HTML
//! path (`render_repeat` / `render_component`) and the SVG/diagram path
//! (`diagram_children`). Both reduce to `Block::expand_bodies`
//! (wcl_lang), which is `OnceLock`-cached per block, so the collect and
//! render passes see byte-identical expansions.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use wcl_lang::ast::control::{ELSE_KIND, FOR_KIND, FOR_LIST, FOR_NAME, IF_KIND, IF_TEST};
use wcl_lang::{Block, Document, EvalError, Expander, MAX_EXPANDED_BLOCKS, Value};

use crate::inline::InlinePatterns;

use super::lower::record_lower_error;
use super::{MAX_LOWER_DEPTH, field_bool, label_string};

/// The structural slot a component instance's unclaimed child blocks fill,
/// and the one a `wdoc_content` marker places.
const CONTENT_SLOT: &str = "content";

/// `true` as soon as `pred` matches `block` or any block
/// [`block_tree_walk`] reaches from it. Drives the map detection that
/// makes a diagram interactive (`uses_map`).
pub(crate) fn block_tree_any<F: Fn(&Block<'_>) -> bool>(block: &Block<'_>, pred: &F) -> bool {
    block_tree_walk(block, &mut |b| pred(b))
}

/// Call `visit` on `block`, every descendant in its raw block subtree, and
/// — when a block is a `wdoc_component` instance — every block in the
/// component definition's body, stopping as soon as `visit` returns `true`.
/// Returns whether it stopped early. Drives the player-asset detection
/// (the build's one scan for terminals, pan/zoom diagrams, maps and
/// dopesheets): a feature used *only* inside a component body (which never
/// appears in the page's raw block tree, since the page holds the instance
/// block) still ships its JS/CSS.
///
/// Each component definition's body is walked at most once per call: it
/// is static (the def's body isn't slot-expanded here), so a second walk
/// could find nothing the first did not. That bounds a self-referential
/// component, and one that instantiates itself several times, which a
/// depth cap alone would walk `k^depth` times. Raw-subtree recursion is
/// bounded by the finite block tree. Detection-only: it reads the static
/// definition, so — unlike [`expand_container_children`] — it evaluates
/// no `each` / slot expressions and records no lowering errors.
pub(crate) fn block_tree_walk(
    block: &Block<'_>,
    visit: &mut dyn FnMut(&Block<'_>) -> bool,
) -> bool {
    fn go(
        block: &Block<'_>,
        visit: &mut dyn FnMut(&Block<'_>) -> bool,
        walked: &mut HashSet<String>,
    ) -> bool {
        visit(block)
            || block.blocks().any(|b| go(&b, visit, walked))
            || (walked.insert(block.kind().to_string())
                && block
                    .doc()
                    .kind_declarer(block.kind())
                    .is_some_and(|def| def.blocks().any(|b| go(&b, visit, walked))))
    }
    go(block, visit, &mut HashSet::new())
}

/// The blocks `block` generates, or `None` when it generates nothing and
/// is authored content in its own right. **The one place that decides
/// which kinds expand** — both the language's `@children` projections
/// (through [`WdocExpander`]) and the render path's
/// [`flatten_container_child`] ask here, so the two can't drift over what
/// counts as a generator.
///
/// `wdoc_content` is deliberately absent: it is a placement marker, so it
/// is `@contextual` (it may appear wherever a `ContentBlock` may) but the
/// renderer — not an expansion — fills it with the instance's own
/// children, and it must survive the flatten as itself.
///
/// `charged` counts the expansion against the render path's
/// [`MAX_EXPANDED_BLOCKS`] budget. [`WdocExpander`] passes `false`: the
/// language walk that calls it keeps its own count and reports its own
/// [`EvalError::ExpansionLimit`].
fn generated_children<'a>(block: &Block<'a>, charged: bool) -> Option<Vec<Block<'a>>> {
    let generated = match block.kind() {
        kind if is_generator(kind) => generator_children(block),
        _ if !is_instance(block) => return None,
        _ => instance_def(block).map_or_else(Vec::new, |def| component_children(block, &def)),
    };
    Some(if charged {
        charge_expansion(block, generated)
    } else {
        generated
    })
}

/// Whether `kind` generates blocks from data where it stands: a `for`, an
/// `if`, or the older `wdoc_repeater`. Unlike an instance of a component,
/// it is never an item of its own; what it generates takes its place.
pub(crate) fn is_generator(kind: &str) -> bool {
    matches!(kind, "wdoc_repeater" | FOR_KIND | IF_KIND)
}

/// The blocks a generator puts in its place, as [`is_generator`] defines
/// one. Empty past the render path's expansion budget (see
/// [`charge_expansion`]).
pub(crate) fn expand_generator<'a>(block: &Block<'a>) -> Vec<Block<'a>> {
    charge_expansion(block, generator_children(block))
}

/// [`expand_generator`] without the budget.
fn generator_children<'a>(block: &Block<'a>) -> Vec<Block<'a>> {
    let generated = if block.kind() == IF_KIND {
        condition_children(block)
    } else {
        repeater_children(block)
    };
    check_expanded(&generated);
    generated
}

/// The branch of an `if` its test picks. A test that is not a `bool` is
/// the build's error.
fn condition_children<'a>(block: &Block<'a>) -> Vec<Block<'a>> {
    let Some(test) = block.field(IF_TEST) else {
        return Vec::new();
    };
    let holds = match test.value() {
        Ok(Value::Bool(holds)) => *holds,
        Ok(other) => {
            record_lower_error(
                block,
                EvalError::user_error(
                    format!(
                        "the test of an `if` must be a bool, not {}; compare it, as in \
                         `if value != none`",
                        other.type_name()
                    ),
                    test.span(),
                ),
            );
            return Vec::new();
        }
        Err(e) => {
            record_lower_error(block, e.clone());
            return Vec::new();
        }
    };
    if holds {
        block.blocks().filter(|b| b.kind() != ELSE_KIND).collect()
    } else {
        block
            .block(ELSE_KIND)
            .map(|otherwise| otherwise.blocks().collect())
            .unwrap_or_default()
    }
}

/// Hold blocks an expansion generated to their schemas. The check of the
/// document stops at a loop and at a component's body, since neither
/// means anything before its names are bound; here they are.
///
/// A marker that places a content slot is no kind of its own, so what the
/// schema says of it is left out.
fn check_expanded(blocks: &[Block<'_>]) {
    fn markers(block: &Block<'_>, out: &mut HashSet<(usize, usize)>) {
        if content_at(block).is_some() {
            let span = block.span();
            out.insert((span.start, span.end.saturating_sub(span.start)));
            return;
        }
        for child in block.blocks() {
            markers(&child, out);
        }
    }
    for block in blocks {
        // A block with no schema is a marker, a fill of the page's
        // template, or a mistake the renderer reports. A nested loop is
        // checked when it expands in turn.
        if block.schema().is_none() || block.is_contextual() || content_at(block).is_some() {
            continue;
        }
        let errors = block.schema_errors();
        if errors.is_empty() {
            continue;
        }
        let mut placed = HashSet::new();
        markers(block, &mut placed);
        for error in errors {
            let is_marker = matches!(error, EvalError::SchemaViolation { span, .. }
                if placed.contains(&(span.offset(), span.len())));
            if !is_marker {
                record_lower_error(block, error.clone());
            }
        }
    }
}

/// What the content slot `marker` stands for holds, or `None` when the
/// block is not a marker. `wdoc_content` places the slot called
/// `content`; any other slot is placed by its own name.
pub(crate) fn content_at<'a>(marker: &Block<'a>) -> Option<Vec<Block<'a>>> {
    let slot = if marker.kind() == "wdoc_content" {
        CONTENT_SLOT
    } else {
        marker.kind()
    };
    marker.structural_slot_content(slot)
}

thread_local! {
    /// Blocks the render path has generated in the expansion tree it is
    /// currently inside, on this thread. See [`charge_expansion`].
    static EXPANDED: Cell<usize> = const { Cell::new(0) };
}

/// Count `generated` — what expanding `block` produced — against the
/// render path's [`MAX_EXPANDED_BLOCKS`] budget, and pass it through while
/// the budget holds.
///
/// The depth cap alone still lets a component that instantiates itself
/// twice generate `2^32` blocks, so the budget bounds one expansion tree
/// in total: it restarts at an authored generator (binding depth 0, the
/// root of a tree) and accumulates through every nested expansion under
/// it. Past the budget the expansion records
/// [`EvalError::ExpansionLimit`] — the build's error — and yields
/// nothing, so every expansion still pending in the tree ends at once.
fn charge_expansion<'a>(block: &Block<'a>, generated: Vec<Block<'a>>) -> Vec<Block<'a>> {
    let within = EXPANDED.with(|count| {
        let base = if block.binding_scope_depth() == 0 {
            0
        } else {
            count.get()
        };
        let total = base.saturating_add(generated.len());
        count.set(total);
        total <= MAX_EXPANDED_BLOCKS
    });
    if within {
        return generated;
    }
    record_lower_error(
        block,
        EvalError::expansion_limit(
            block.kind(),
            format!("the limit of {MAX_EXPANDED_BLOCKS} generated blocks"),
            block.span(),
        ),
    );
    Vec::new()
}

/// wdoc's [`Expander`] — the one answer to "what does this
/// `@contextual` block generate?", registered on every
/// [`wdoc_environment`](crate::wdoc_environment) so the language's
/// `@children` projections expand through exactly the code the renderer
/// does. One step only: the language recurses through nested contextual
/// blocks itself (and applies its own depth cap), which is what
/// [`flatten_container_child`] does for the render path.
pub struct WdocExpander;

impl Expander for WdocExpander {
    fn expand<'a>(&self, block: &Block<'a>) -> Vec<Block<'a>> {
        generated_children(block, false).unwrap_or_default()
    }
}

/// Flatten a container's children, replacing every loop, condition and
/// component instance (recursively, in place) with the blocks it generates;
/// every other kind passes through unchanged — including `container`, whose
/// own children flatten when *it* is collected.
///
/// For a container whose children are data rather than shapes (the rows of
/// a `node_table`, the nodes of a `tree`). A place that lays its children
/// out uses [`placed_children`], where an instance is one item.
///
/// The expanded blocks carry their per-element / per-slot binding scope, so
/// a node's `id`, `label`, `x`/`y`, slot fields, etc. resolve against the
/// data.
pub(crate) fn expand_container_children<'a>(block: &Block<'a>) -> Vec<Block<'a>> {
    let mut out = Vec::new();
    for child in block.blocks() {
        flatten_child(child, false, &mut out);
    }
    out
}

/// [`expand_container_children`], but with each component instance left
/// whole: the children of a container that lays them out.
pub(crate) fn placed_children<'a>(block: &Block<'a>) -> Vec<Block<'a>> {
    let mut out = Vec::new();
    for child in block.blocks() {
        flatten_child(child, true, &mut out);
    }
    out
}

/// The blocks a component instance's body gives, with the instances among
/// them left whole. `None` when `block` is no instance, and empty past the
/// recursion cap.
pub(crate) fn instance_body<'a>(block: &Block<'a>) -> Option<Vec<Block<'a>>> {
    if !is_instance(block) {
        return None;
    }
    let mut out = Vec::new();
    if block.binding_scope_depth() <= MAX_LOWER_DEPTH {
        for child in generated_children(block, true)? {
            flatten_child(child, true, &mut out);
        }
    }
    Some(out)
}

/// Whether `block` instantiates a component, by its name or through
/// `wdoc_instance`.
pub(crate) fn is_instance(block: &Block<'_>) -> bool {
    block.kind() == "wdoc_instance" || block.doc().kind_declarer(block.kind()).is_some()
}

/// Append what `child` contributes to the container it sits in.
fn flatten_child<'a>(child: Block<'a>, whole_instances: bool, out: &mut Vec<Block<'a>>) {
    // Stop runaway self-referential expansion (mirrors the HTML guard).
    if child.binding_scope_depth() > MAX_LOWER_DEPTH {
        return;
    }
    if child.kind() == "wdoc_content" || content_at(&child).is_some() {
        fill_content_slot(&child, &mut |child| {
            flatten_child(child.clone(), whole_instances, out);
            Ok::<(), std::convert::Infallible>(())
        })
        .expect("infallible content-slot flatten");
    } else if whole_instances && is_instance(&child) {
        out.push(child);
    } else if let Some(generated) = generated_children(&child, true) {
        for child in generated {
            flatten_child(child, whole_instances, out);
        }
    } else {
        out.push(child);
    }
}

/// The body of a `for` or a `wdoc_repeater`, once per element of its list,
/// with the element bound to the loop name (a repeater's `as`, default
/// `it`). Each block carries the per-element binding scope. A list that is
/// `none` has no elements; anything else that is no list is the build's
/// error.
fn repeater_children<'a>(block: &Block<'a>) -> Vec<Block<'a>> {
    let (list_field, name_field) = if block.kind() == FOR_KIND {
        (FOR_LIST, FOR_NAME)
    } else {
        ("each", "as")
    };
    let Some(each) = block.field(list_field) else {
        record_lower_error(
            block,
            EvalError::user_error(
                format!(
                    "`{}` needs the list to repeat over: `{list_field} = …`",
                    block.kind()
                ),
                block.span(),
            ),
        );
        return Vec::new();
    };
    let items = match each.value() {
        Ok(Value::List(items)) => items.clone(),
        Ok(Value::None) => return Vec::new(),
        Ok(other) => {
            record_lower_error(
                block,
                EvalError::user_error(
                    format!(
                        "`{}` repeats over a list, but this is {}",
                        block.kind(),
                        other.type_name()
                    ),
                    each.span(),
                ),
            );
            return Vec::new();
        }
        Err(e) => {
            record_lower_error(block, e.clone());
            return Vec::new();
        }
    };
    let as_name = block
        .field(name_field)
        .and_then(|f| f.value().ok().cloned())
        .and_then(|v| match v {
            Value::Symbol(s) | Value::Identifier(s) | Value::Utf8(s) => Some(s),
            _ => None,
        })
        .unwrap_or_else(|| "it".to_string());
    let binding_sets: Vec<Arc<Vec<(String, Value)>>> = std::sync::Arc::unwrap_or_clone(items)
        .into_iter()
        .map(|el| Arc::new(vec![(as_name.clone(), el)]))
        .collect();
    block
        .expand_bodies(block, binding_sets)
        .into_iter()
        .flatten()
        .collect()
}

/// The bodies of every `partial` whose `tag` matches `want`, gathered
/// across the whole document — the root source and its eagerly-imported
/// files (`Document::blocks` walks `all_sources`) — recursing into nested
/// blocks, in deterministic document order. Returns the flattened child
/// blocks of the matching partials, ready to render via each backend's
/// per-block entrypoint, exactly like `expand_generator`.
///
/// Does not descend into a partial's own body looking for further
/// partials — a body is content, not a nesting site — so a partial nested
/// inside another partial's body is part of that body, not collected
/// twice. Lazily-imported (block-scoped `import`) files are not reachable,
/// matching how `page` / `wdoc_component` already resolve.
pub(crate) fn collect_partials<'a>(doc: &'a Document, want: &str) -> Vec<Block<'a>> {
    let mut out = Vec::new();
    for top in doc.blocks() {
        gather_partials(&top, want, &mut out);
    }
    out
}

/// Collect every `partial` of the named kind beneath `block`.
fn gather_partials<'a>(block: &Block<'a>, want: &str, out: &mut Vec<Block<'a>>) {
    if block.kind() == "partial" {
        if label_string(block).as_deref() == Some(want) {
            out.extend(block.blocks());
        }
        return;
    }
    for child in block.blocks() {
        gather_partials(&child, want, out);
    }
}

/// Whether the document has a `partial` of this tag, even an empty one.
fn has_partial(doc: &Document, want: &str) -> bool {
    fn within(block: &Block<'_>, want: &str) -> bool {
        if block.kind() == "partial" {
            return label_string(block).as_deref() == Some(want);
        }
        block.blocks().any(|child| within(&child, want))
    }
    doc.blocks().any(|top| within(&top, want))
}

thread_local! {
    /// Tags whose `collect` is currently being rendered on this thread.
    /// Guards against a collected partial body that itself contains a
    /// `collect` of an ancestor tag (collect → partial → collect cycle),
    /// which plain block recursion — unlike repeater/component expansion —
    /// would not bound via `binding_scope_depth`.
    static ACTIVE_COLLECTS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// RAII guard returned by [`enter_collect`]; removes the tag from the
/// active set when dropped.
pub(crate) struct CollectGuard(String);

impl Drop for CollectGuard {
    fn drop(&mut self) {
        ACTIVE_COLLECTS.with(|set| {
            set.borrow_mut().remove(&self.0);
        });
    }
}

/// Begin collecting `tag`. Returns a guard while the tag was not already
/// being collected on this thread; returns `None` if it is (a re-entrant
/// cycle), in which case the caller renders nothing.
pub(crate) fn enter_collect(tag: &str) -> Option<CollectGuard> {
    ACTIVE_COLLECTS.with(|set| {
        if set.borrow().contains(tag) {
            None
        } else {
            set.borrow_mut().insert(tag.to_string());
            Some(CollectGuard(tag.to_string()))
        }
    })
}

thread_local! {
    /// Body addresses whose `project` is currently rendering on this thread.
    /// Guards a body that projects itself (`project a` inside `body a`),
    /// which plain block recursion — unlike repeater / component expansion —
    /// would not bound via `binding_scope_depth`. Mirrors `ACTIVE_COLLECTS`.
    static ACTIVE_PROJECTS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// RAII guard returned by [`enter_project`]; removes the address from the
/// active set when dropped.
pub(crate) struct ProjectGuard(String);

impl Drop for ProjectGuard {
    fn drop(&mut self) {
        ACTIVE_PROJECTS.with(|set| {
            set.borrow_mut().remove(&self.0);
        });
    }
}

/// Begin projecting the body at `path`. Returns a guard while that address
/// was not already being projected on this thread; returns `None` on a
/// re-entrant cycle, in which case the caller renders nothing.
pub(crate) fn enter_project(path: &str) -> Option<ProjectGuard> {
    ACTIVE_PROJECTS.with(|set| {
        if set.borrow().contains(path) {
            None
        } else {
            set.borrow_mut().insert(path.to_string());
            Some(ProjectGuard(path.to_string()))
        }
    })
}

/// The document path(s) a `project` block addresses — its `from` field
/// evaluated to one or more `Value::DataPath` references (a single `@child`
/// body, or a list from a `@children` body slot). Empty when `from` is
/// absent or doesn't evaluate to a reference, which the caller surfaces as a
/// diagnostic.
pub(crate) fn project_target_paths(block: &Block<'_>) -> Vec<String> {
    fn path_of(v: &Value) -> Option<String> {
        match v {
            Value::DataPath { segments, .. } if !segments.is_empty() => Some(segments.join(".")),
            _ => None,
        }
    }
    let Some(Ok(value)) = block.field("from").map(|f| f.value().cloned()) else {
        return Vec::new();
    };
    match value {
        Value::List(items) => items.iter().filter_map(path_of).collect(),
        v => path_of(&v).into_iter().collect(),
    }
}

/// Handle the structural block kinds every backend treats identically,
/// so HTML / PDF / Markdown dispatch them once instead of three times:
///
/// - an `@only` / `@except`-filtered block contributes nothing;
/// - speaker `notes` and Markdown `frontmatter` never render as page
///   content (front matter is read separately by the Markdown target);
/// - a `partial` deposit renders at its source only with
///   `show_here = true`;
/// - a `collect` gathers every matching `partial`'s body across the
///   document, cycle-guarded (the guard is held across the recursion).
///
/// Children are fed back through `recurse` (the backend's own per-block
/// entry point). Returns `Some(outcome)` when the block was one of these
/// kinds and is fully handled; `None` means "not structural — run your
/// own dispatch". `fragment` is deliberately NOT handled here: HTML
/// wraps fragment children in a step-reveal `<div>`, so only the static
/// backends treat it as transparent.
pub(crate) fn walk_structural<'a, E>(
    doc: &'a Document,
    block: &Block<'a>,
    patterns: &InlinePatterns,
    recurse: &mut dyn FnMut(&Block<'a>) -> Result<(), E>,
) -> Option<Result<(), E>> {
    if !crate::visibility::block_visible(block, patterns) {
        return Some(Ok(()));
    }
    if block.kind() == "wdoc_content" || content_at(block).is_some() {
        return Some(fill_content_slot(block, recurse));
    }
    // Static projections do not apply an HTML layout, but a bare named fill
    // still contributes its children in source order. Slot declarations are
    // host-scoped (there is intentionally no global language schema), so the
    // host recognizes the wrapper from its own template vocabulary here.
    let is_layout_fill = doc
        .blocks()
        .filter(|candidate| candidate.kind() == "template")
        .any(|template| {
            template
                .blocks()
                .filter(|candidate| candidate.kind() == "slot")
                .filter_map(|slot| label_string(&slot))
                .any(|name| name == block.kind())
        });
    if is_layout_fill {
        for child in block.blocks() {
            if let Err(err) = recurse(&child) {
                return Some(Err(err));
            }
        }
        return Some(Ok(()));
    }
    match block.kind() {
        "notes" | "frontmatter" => Some(Ok(())),
        "partial" => {
            if field_bool(block, "show_here") == Some(true) {
                for child in block.blocks() {
                    if let Err(e) = recurse(&child) {
                        return Some(Err(e));
                    }
                }
            }
            Some(Ok(()))
        }
        "collect" => {
            let tag = label_string(block).unwrap_or_default();
            let Some(_guard) = enter_collect(&tag) else {
                return Some(Ok(()));
            };
            let partials = collect_partials(doc, &tag);
            if partials.is_empty() && !has_partial(doc, &tag) {
                record_lower_error(
                    block,
                    EvalError::user_error(
                        format!("`collect {tag}` finds nothing: no `partial {tag}` exists"),
                        block.span(),
                    ),
                );
            }
            for child in partials {
                if let Err(e) = recurse(&child) {
                    return Some(Err(e));
                }
            }
            Some(Ok(()))
        }
        // A `body` is content attached to a data record, reached only via
        // `project`; it never renders at its own definition site. (It isn't a
        // `ContentBlock`, so it normally can't appear as page content at all —
        // this arm keeps it inert if it ever does.)
        "body" => Some(Ok(())),
        "project" => {
            let paths = project_target_paths(block);
            if paths.is_empty() {
                record_lower_error(
                    block,
                    EvalError::user_error(
                        "`project`'s `from` did not resolve to a body reference; it must name an \
                         addressable `body` (e.g. a `@by_ref` property of the data being \
                         generated from)"
                            .to_string(),
                        block.span(),
                    ),
                );
                return Some(Ok(()));
            }
            for path in paths {
                // A body that projects itself renders nothing for the inner
                // hit (the guard); the outer projection still completes.
                let Some(_guard) = enter_project(&path) else {
                    continue;
                };
                match doc.get(&path).and_then(|dr| dr.as_block()) {
                    Some(body) if body.kind() == "body" => {
                        for child in body.blocks() {
                            if let Err(e) = recurse(&child) {
                                return Some(Err(e));
                            }
                        }
                    }
                    _ => record_lower_error(
                        block,
                        EvalError::user_error(
                            format!("`project` target `{path}` did not resolve to a `body`"),
                            block.span(),
                        ),
                    ),
                }
            }
            Some(Ok(()))
        }
        _ => None,
    }
}

/// The template body of a component definition: the `view` of a
/// `component`, or the `wdoc_body` of the older `wdoc_component`.
pub(crate) fn component_view<'a>(def: &Block<'a>) -> Option<Block<'a>> {
    def.block("view").or_else(|| def.block("wdoc_body"))
}

/// Whether a `slot` is a hole for nested blocks (`slot name: content`)
/// rather than a value.
pub(crate) fn is_content_slot(slot: &Block<'_>) -> bool {
    matches!(
        slot.slot_type_ref(),
        Some(wcl_lang::TypeRef::Named { path, .. })
            if path.last().is_some_and(|name| name == "content")
    )
}

/// The slots a component declares, each with its name.
pub(crate) fn component_slots<'a>(def: &Block<'a>) -> impl Iterator<Item = (String, Block<'a>)> {
    def.blocks()
        .filter(|b| matches!(b.kind(), "slot" | "wdoc_slot"))
        .filter_map(|slot| label_string(&slot).map(|name| (name, slot)))
}

/// Whether `block`'s subtree places the content slot `slot`.
pub(crate) fn places_slot(block: &Block<'_>, slot: &str) -> bool {
    block.blocks().any(|child| {
        child.kind() == slot
            || (slot == CONTENT_SLOT && child.kind() == "wdoc_content")
            || places_slot(&child, slot)
    })
}

/// Expand a component instance's body once, binding each declared slot to
/// the instance's matching field or label, or to the slot's `default`.
/// Returns the body's blocks under those bindings. Empty past the render
/// path's expansion budget (see [`charge_expansion`]).
pub(crate) fn expand_component_children<'a>(
    instance: &Block<'a>,
    def: &Block<'a>,
) -> Vec<Block<'a>> {
    charge_expansion(instance, component_children(instance, def))
}

/// The value `instance` gives the slot `name`: its field of that name, or
/// the label the slot's `@inline(N)` takes. A value that fails to evaluate
/// is the build's error, so the slot is not silently bound to `none`.
fn slot_value(instance: &Block<'_>, name: &str, slot: &Block<'_>) -> Option<Value> {
    if let Some(field) = instance.field(name) {
        return match field.value() {
            Ok(v) => Some(v.clone()),
            Err(e) => {
                record_lower_error(instance, e.clone());
                None
            }
        };
    }
    let label = slot
        .decorators()
        .find(|d| d.name() == "inline")?
        .positional()
        .ok()?
        .first()
        .and_then(super::value_as_i64)?;
    match instance.labels() {
        Ok(labels) => labels.into_iter().nth(usize::try_from(label).ok()?),
        Err(e) => {
            record_lower_error(instance, e);
            None
        }
    }
}

/// [`expand_component_children`] without the budget.
fn component_children<'a>(instance: &Block<'a>, def: &Block<'a>) -> Vec<Block<'a>> {
    let mut bindings: Vec<(String, Value)> = Vec::new();
    // `content` is always there, so that a body's marker never reaches the
    // content of the component around it.
    let mut structural_slots: std::collections::BTreeMap<String, Vec<Block<'a>>> =
        [(CONTENT_SLOT.to_string(), Vec::new())].into();
    for (name, slot) in component_slots(def) {
        if is_content_slot(&slot) {
            structural_slots.insert(name, Vec::new());
            continue;
        }
        let value = slot_value(instance, &name, &slot)
            .or_else(|| slot.field("default").and_then(|f| f.value().ok().cloned()))
            .unwrap_or(Value::None);
        bindings.push((name, value));
    }
    let Some(body) = component_view(def) else {
        return Vec::new();
    };
    let mut loose = None;
    for child in instance.blocks() {
        if child.kind() != CONTENT_SLOT
            && let Some(slot) = structural_slots.get_mut(child.kind())
        {
            slot.extend(child.blocks());
            continue;
        }
        loose.get_or_insert_with(|| child.clone());
        let content = structural_slots
            .get_mut(CONTENT_SLOT)
            .expect("`content` is always there");
        // The slot may be filled by its name too. With nothing in it, that
        // name is the marker of the component around this instance, which
        // hands its own content on.
        if child.kind() == CONTENT_SLOT
            && child.schema().is_none()
            && child.blocks().next().is_some()
        {
            content.extend(child.blocks());
        } else {
            content.push(child);
        }
    }
    if let Some(first) = loose
        && !places_slot(&body, CONTENT_SLOT)
    {
        record_lower_error(
            &first,
            EvalError::user_error(
                format!(
                    "component `{name}` has no place for the `{}` inside it; declare \
                     `slot content: content?` in `{name}` and put `content {{}}` in its body",
                    first.kind(),
                    name = label_string(def).unwrap_or_default(),
                ),
                first.span(),
            ),
        );
    }
    let children = instance
        .expand_bodies_with_slots(&body, vec![Arc::new(bindings)], Rc::new(structural_slots))
        .into_iter()
        .next()
        .unwrap_or_default();
    check_expanded(&children);
    children
}

/// Walk a component definition under its instance bindings and structural
/// content scope. Backends supply only their ordinary per-block recursion;
/// component expansion and slot lookup are defined once here.
///
/// This is the page's walk: a component in a diagram goes through
/// [`placed_children`]. A field that places an instance in a diagram has
/// no meaning here, and says so.
pub(crate) fn walk_component<'a, E>(
    instance: &Block<'a>,
    def: &Block<'a>,
    recurse: &mut dyn FnMut(&Block<'a>) -> Result<(), E>,
) -> Result<(), E> {
    if instance.binding_scope_depth() > MAX_LOWER_DEPTH {
        return Ok(());
    }
    for name in PLACEMENT_FIELDS {
        if matches!(*name, "id" | "class") {
            continue;
        }
        if let Some(field) = placement_field(instance, def, name) {
            record_lower_error(
                instance,
                EvalError::user_error(
                    format!(
                        "`{name}` places a component in a diagram, and `{}` is on a page; to \
                         pass it to the component, declare `slot {name}` there",
                        label_string(def).unwrap_or_default()
                    ),
                    field.span(),
                ),
            );
        }
    }
    for child in expand_component_children(instance, def) {
        recurse(&child)?;
    }
    Ok(())
}

/// The fields every component instance takes without declaring them: those
/// of `Widget` in `lib/wireframe.wcl`.
pub(crate) const PLACEMENT_FIELDS: &[&str] = &[
    "id",
    "class",
    "disabled",
    "x",
    "y",
    "width",
    "height",
    "anchor_left",
    "anchor_right",
    "anchor_top",
    "anchor_bottom",
    "connect_points",
    "theme",
    "accent",
    "mode",
];

/// The placement field `name` as `instance` writes it. `None` when it does
/// not, or when the component declares a slot of that name: the field is
/// the slot's value then.
fn placement_field<'a>(
    instance: &Block<'a>,
    def: &Block<'a>,
    name: &str,
) -> Option<wcl_lang::Field<'a>> {
    let field = instance.field(name)?;
    component_slots(def)
        .all(|(slot, _)| slot != name)
        .then_some(field)
}

/// The value of the placement field `name` on an instance; see
/// [`PLACEMENT_FIELDS`]. A value that fails to evaluate is the build's
/// error.
pub(crate) fn placement<'a>(instance: &Block<'a>, name: &str) -> Option<&'a Value> {
    let field = placement_field(instance, &instance_def(instance)?, name)?;
    match field.value() {
        Ok(v) => Some(v),
        Err(e) => {
            record_lower_error(instance, e.clone());
            None
        }
    }
}

/// Fill the current component's content slot as block nodes during
/// recursion. A `wdoc_content` with no component around it is the build's
/// error.
pub(crate) fn fill_content_slot<'a, E>(
    marker: &Block<'a>,
    recurse: &mut dyn FnMut(&Block<'a>) -> Result<(), E>,
) -> Result<(), E> {
    let Some(content) = content_at(marker) else {
        record_lower_error(
            marker,
            EvalError::user_error(
                "`wdoc_content` is outside a component, so there is no content to place"
                    .to_string(),
                marker.span(),
            ),
        );
        return Ok(());
    };
    for child in &content {
        recurse(child)?;
    }
    Ok(())
}

/// The component name a `wdoc_instance` selects — its `component` field
/// evaluated to a string (a `utf8` / `symbol` / `identifier` value). `None`
/// when the field is absent or not a name-like scalar.
fn instance_component_name(instance: &Block<'_>) -> Option<String> {
    instance
        .field("component")
        .and_then(|f| f.value().ok().cloned())
        .and_then(|v| match v {
            Value::Utf8(s) | Value::Symbol(s) | Value::Identifier(s) => Some(s),
            _ => None,
        })
}

/// The definition of the component `block` instantiates, by its own kind
/// or through `wdoc_instance`.
pub(crate) fn instance_def<'a>(block: &Block<'a>) -> Option<Block<'a>> {
    if block.kind() == "wdoc_instance" {
        instance_target_def(block)
    } else {
        block.doc().kind_declarer(block.kind())
    }
}

/// The component definition a `wdoc_instance` targets — the component
/// whose name is the instance's `component` field value. A name no
/// component has is the build's error, and `None`.
pub(crate) fn instance_target_def<'a>(instance: &Block<'a>) -> Option<Block<'a>> {
    let name = instance_component_name(instance);
    let def = name
        .as_deref()
        .and_then(|name| instance.doc().kind_declarer(name));
    if def.is_none() {
        let problem = match &name {
            Some(name) => format!("`wdoc_instance` names no component: `{name}` is not declared"),
            None => "`wdoc_instance` needs `component`, the name of a component".to_string(),
        };
        record_lower_error(instance, EvalError::user_error(problem, instance.span()));
    }
    def
}

/// Expand a `wdoc_instance` — the render-by-reference counterpart to writing
/// a component's name as a block. Resolves the target component from the
/// instance's `component` value, then binds each declared slot through the
/// shared [`expand_component_children`]. Empty when `component` names no
/// declared component.
pub(crate) fn expand_instance_children<'a>(instance: &Block<'a>) -> Vec<Block<'a>> {
    let Some(def) = instance_target_def(instance) else {
        return Vec::new();
    };
    expand_component_children(instance, &def)
}
