//! Per-item evaluation caches.
//!
//! Each AST item gets one [`ItemCells`] entry. The cell holds memoised
//! decorator-argument values plus a discriminated payload that mirrors the
//! AST variant ([`ItemCellKind`]). Field evaluation results are stored in
//! [`FieldCell`]. Synthesised table rows produced at
//! cells-build time live in [`SynthRow`] so the view layer can iterate them
//! without re-synthesising.
//!
//! Imported files arrive as [`LoadedImport`] — same shape as a document
//! body (`items + cells + symbols + eager imports`), threaded through
//! resolution and used by the `Block::resolve_root` fallback.
//!
//! Cells are constructed up-front in `BlockCells::build` / `ItemCells::build`;
//! later evaluation only writes into the `OnceLock`s.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::ast::{self, Span};
use crate::diagnostics::EvalError;
use crate::symbols::SymbolIndex;
use crate::value::Value;

use super::lookup::NameIndex;

#[derive(Debug)]
/// Memo for one field's value. Whether the field is being forced right
/// now is tracked per thread on the evaluation stack
/// ([`super::eval_stack`]), keyed by this cell's address, so a
/// re-entrant force reports an `EvalError::Cycle` instead of
/// overflowing the stack.
pub(crate) struct FieldCell {
    /// The evaluated result, written once on first force. Errors are
    /// cached too, so a failing field reports identically on every read.
    pub(crate) value: OnceLock<Result<Value, EvalError>>,
}

impl FieldCell {
    /// An empty, unforced cell.
    pub(crate) fn new() -> Self {
        Self {
            value: OnceLock::new(),
        }
    }
}

/// Per-decorator cache for evaluated positional and named arguments.
#[derive(Debug, Default)]
pub(crate) struct DecoratorCell {
    /// Positional arguments, evaluated together on first read.
    pub(crate) positional: OnceLock<Result<Vec<Value>, EvalError>>,
    /// Named arguments, evaluated together on first read.
    pub(crate) named: OnceLock<HashMap<String, Result<Value, EvalError>>>,
}

#[derive(Debug)]
/// The evaluation caches for one AST item: its decorators, plus
/// whatever else its particular kind needs.
pub(crate) struct ItemCells {
    /// One cell per decorator, index-aligned with the item's decorators.
    pub(crate) decorators: Vec<DecoratorCell>,
    /// Caches specific to this item's kind.
    pub(crate) kind: ItemCellKind,
}

#[derive(Debug)]
/// The per-kind half of [`ItemCells`], mirroring [`ast::Item`].
pub(crate) enum ItemCellKind {
    /// A `name = expr` field.
    Field(FieldCell),
    /// `let name = expr` item. Reuses `FieldCell` for the memoised
    /// value; evaluated on first name
    /// resolution, never as document output.
    Let(FieldCell),
    /// A block instance, whose body has cells of its own.
    Block {
        /// The block's evaluated labels.
        labels: OnceLock<Result<Vec<Value>, EvalError>>,
        /// Cells for the body items, index-aligned with them.
        items: Vec<ItemCells>,
        /// Lazy schema-content validation cache. Populated on first call
        /// to `Block::schema_errors()`.
        schema_validation: OnceLock<Vec<EvalError>>,
        /// Synthesised `Block`s from `Item::Table` rows, built once at
        /// cells-build time. Each entry remembers the parent field
        /// name the row's table-header bound to; the `kind` is left
        /// blank in the stored AST and overridden at view time using
        /// the parent type's `@children(kind)` declaration.
        synth_rows: Vec<SynthRow>,
        /// Synthesised `Block`s from a *computed* `@children(kind)` /
        /// `@child(kind)` field — i.e. `field = <list expr>` in place of
        /// nested block literals (a "splice"). Unlike `synth_rows`, these
        /// can't be built at cells-build time: the RHS expression
        /// (`map(...)`) needs the scope chain + lazy evaluation, only
        /// available at view time. Populated on first projection /
        /// `blocks()` walk via `Block::computed_children`. Each child is
        /// value-backed: its label/field cells are pre-seeded with the
        /// record's values, so reads never touch the placeholder AST.
        computed_children: OnceLock<Vec<SynthChild>>,
        /// Body expansions for a `@contextual` block — one per binding
        /// set (one for an instantiated body; one per element for a
        /// repetition). Each holds a **fresh** copy of the body's
        /// evaluation cells so the same body AST evaluated under different
        /// bindings (repeated instances, loop iterations) doesn't collide
        /// in the shared field-value cache. Built once, lazily, by
        /// `Block::expand_bodies` (renderer-driven).
        expansions: OnceLock<Vec<Expansion>>,
        /// Memo for the Value-producing `Block::typed_field` projections
        /// (`@connections`, union `@children`/`@child`), keyed by
        /// (block kind, field name). Without it every reference
        /// re-projected the block's connection statements / re-reified
        /// its children. The kind in the key keeps the cache sound for
        /// cells viewed under a `kind_override` (synth table rows).
        /// Expansion cells are fresh per binding set, so per-binding
        /// projections never collide here.
        typed_proj_memo: std::sync::RwLock<HashMap<(String, String), Value>>,
        /// `true` if any direct child item is an `Item::Import`. A lazy
        /// in-block import can splice lets/fields invisible to any
        /// open-time name scan, so `eval_call`'s builtin fast path
        /// stands down when such a block is on the scope chain.
        has_block_imports: bool,
        /// Memo for `Block::can_bind_name`, keyed by the viewed kind
        /// (`kind_override` variance): every name this block's scope
        /// frame could bind — lets / fields / nested kinds / table
        /// headers across its realized sources, plus its schema's
        /// effective field names. `scope_lookup` skips the frame's
        /// per-item scans when the resolving name is absent.
        bindable_names: std::sync::RwLock<HashMap<String, std::sync::Arc<HashSet<String>>>>,
        /// By-name index over the body's own items, so `Block::field` /
        /// `block` / `find_let` stay constant-time in a wide body. Built
        /// on the first lookup that needs it.
        name_index: OnceLock<NameIndex>,
    },
    /// A `type` declaration.
    TypeDecl {
        /// One inner Vec per `ast::TypeDecl.fields[i]`, holding cells for
        /// that field's decorators.
        field_decorators: Vec<Vec<DecoratorCell>>,
        /// Field name to its first position in `ast::TypeDecl.fields`,
        /// built on the first `TypeDecl::field` lookup of a wide type —
        /// a `@document` schema is asked once per top-level field.
        field_index: OnceLock<HashMap<String, usize>>,
    },
    /// An `interface` declaration.
    InterfaceDecl {
        /// One inner Vec per `ast::InterfaceDecl.fields[i]`, holding cells
        /// for that field's decorators.
        field_decorators: Vec<Vec<DecoratorCell>>,
    },
    /// A `union` declaration.
    UnionDecl {
        /// One inner Vec per variant, holding cells for that variant's
        /// own decorators.
        variant_decorators: Vec<Vec<DecoratorCell>>,
        /// `[variant_idx][field_idx]` decorator cells for record-variant
        /// fields. Empty inner vecs for non-record variants.
        variant_field_decorators: Vec<Vec<Vec<DecoratorCell>>>,
    },
    /// A `symbol_set` declaration.
    SymbolSetDecl {
        /// One inner Vec per symbol, holding cells for that symbol's
        /// decorators.
        symbol_decorators: Vec<Vec<DecoratorCell>>,
    },
    /// A `namespace` declaration — nothing to cache.
    NamespaceDecl,
    /// A `use` declaration — nothing to cache.
    UseDecl,
    /// Stub variant for `Item::Table` AST entries. The actual cells
    /// for the rows (synthesised `Block`s) live in the enclosing
    /// block's `table_rows` projection cache, keyed by field name.
    Table,
    /// Lazy import. Populated on first read-access of the enclosing
    /// block, through `imports::force_import`. A top-level import also
    /// gets this cell, marked `top_level`: its files are in the
    /// `eager_imports` of the file that names them, so nothing loads it.
    Import {
        /// As written in the source.
        path: String,
        /// Span of the path string literal — used for error labels.
        path_span: Span,
        /// `true` for an angle-bracket system import resolved through the
        /// registry; `false` for a quoted disk import.
        system: bool,
        /// Resolved file directory for path joins. `None` means the
        /// document had no base directory (e.g. `Document::open`),
        /// which surfaces as an `ImportFailed` on first access.
        base_dir: Option<PathBuf>,
        /// Written at the top level of a file, not in a block.
        top_level: bool,
        /// The loaded file, populated on first access.
        loaded: OnceLock<Result<LoadedImport, EvalError>>,
    },
    /// A `connection` declaration — nothing to cache.
    ConnectionDecl,
    /// A connection statement — nothing to cache.
    Connection,
}

#[derive(Debug)]
/// The root of an evaluation-cache tree: cells for one source's
/// top-level items.
pub(crate) struct BlockCells {
    /// Cells index-aligned with the source's items.
    pub(crate) items: Vec<ItemCells>,
}

/// One synthesised row-Block, owned by a parent `Block` cell. Built
/// at cells-build time from an `Item::Table` row. The `block.kind`
/// field is intentionally blank — the kind comes from the parent
/// type's `@children` decoration at view time.
#[derive(Debug)]
pub(crate) struct SynthRow {
    /// Parent field the table header bound this row to.
    pub(crate) field_name: String,
    /// The synthesised block for this row.
    pub(crate) block: ast::Block,
    /// Evaluation caches for that block.
    pub(crate) cells: ItemCells,
}

/// One synthesised child-Block produced from a computed `@children` /
/// `@child` field (a "splice" — `field = <list expr>`). Built lazily at
/// view time (the RHS needs evaluation). `field_name` is the slot it
/// fills; `kind` is its concrete block kind (set via `kind_override` on
/// the handed-out view). The block's label/field cells are pre-seeded
/// with the source record's values, so `Block::labels` / `Block::field`
/// short-circuit to them — the placeholder AST exprs are never evaluated.
#[derive(Debug)]
pub(crate) struct SynthChild {
    /// Parent field the table header bound this row to.
    pub(crate) field_name: String,
    /// Block kind, filled in from the parent's `@children` at view time.
    pub(crate) kind: String,
    /// The synthesised block itself.
    pub(crate) block: ast::Block,
    /// Evaluation caches for that block.
    pub(crate) cells: ItemCells,
}

/// One body expansion of a `@contextual` block: a binding set (a
/// declarer's parameter values, or a loop variable) plus a fresh copy of the body
/// block's evaluation cells, so each expansion evaluates independently.
#[derive(Debug)]
pub(crate) struct Expansion {
    /// Names bound for this expansion — declarer parameters, or a loop
    /// variable.
    pub(crate) bindings: std::sync::Arc<Vec<(String, Value)>>,
    /// A fresh cell tree, so each expansion evaluates independently.
    pub(crate) cells: ItemCells,
}

/// Result of loading one imported file. Transitive top-level imports
/// inside the loaded file are flattened into `eager_imports`; nested
/// (in-block) imports stay lazy inside `items`/`cells`.
#[derive(Debug)]
pub(crate) struct LoadedImport {
    /// Resolved path of the imported file.
    pub(crate) path: PathBuf,
    /// Raw source text of the imported file, retained so diagnostics
    /// raised against this file's spans can render their snippet against
    /// the correct source (a cross-file eval error otherwise renders
    /// against the root document's text — wrong offsets / `OutOfBounds`).
    pub(crate) source: std::sync::Arc<str>,
    /// Namespace the imported file declares.
    pub(crate) file_ns: Vec<String>,
    /// The imported file's top-level items.
    pub(crate) items: Vec<ast::Item>,
    /// Evaluation caches, index-aligned with `items`.
    pub(crate) cells: Vec<ItemCells>,
    /// Symbols indexed within this loaded file. Paths refer to the
    /// `items`/`cells` arrays in this same struct.
    pub(crate) symbols: SymbolIndex,
    /// By-name index over `items`, built on the first lookup through a
    /// block that splices this file in.
    pub(crate) name_index: OnceLock<NameIndex>,
    /// Top-level imports of the imported file, flattened in.
    pub(crate) eager_imports: Vec<LoadedImport>,
}

impl LoadedImport {
    /// This file, then every file it imports at its top level, transitively.
    pub(crate) fn with_eager_imports(&self) -> Vec<&LoadedImport> {
        let mut out = vec![self];
        for imp in &self.eager_imports {
            out.extend(imp.with_eager_imports());
        }
        out
    }
}

/// One empty cell per decorator, index-aligned with `decs`.
pub(crate) fn make_decorator_cells(decs: &[ast::Decorator]) -> Vec<DecoratorCell> {
    (0..decs.len()).map(|_| DecoratorCell::default()).collect()
}

/// The cache cells for a file's top-level `items`.
pub(crate) fn file_cells(items: &[ast::Item], base_dir: Option<&Path>) -> Vec<ItemCells> {
    items
        .iter()
        .map(|item| {
            let mut cell = ItemCells::build(item, base_dir);
            if let ItemCellKind::Import { top_level, .. } = &mut cell.kind {
                *top_level = true;
            }
            cell
        })
        .collect()
}

impl BlockCells {
    /// Build a cache tree mirroring `items`. `base_dir` is where relative
    /// imports inside them will resolve from.
    pub(crate) fn build(items: &[ast::Item], base_dir: Option<&Path>) -> Self {
        Self {
            items: file_cells(items, base_dir),
        }
    }
}

impl ItemCells {
    /// `true` when these are Block cells whose direct items include a
    /// lazy `import` — see `ItemCellKind::Block::has_block_imports`.
    pub(crate) fn has_block_imports(&self) -> bool {
        matches!(
            &self.kind,
            ItemCellKind::Block {
                has_block_imports: true,
                ..
            }
        )
    }

    /// Build the caches one item needs, recursing into block bodies.
    pub(crate) fn build(item: &ast::Item, base_dir: Option<&Path>) -> Self {
        match item {
            ast::Item::Field(f) => Self {
                decorators: make_decorator_cells(&f.decorators),
                kind: ItemCellKind::Field(FieldCell::new()),
            },
            ast::Item::Let(binding) => Self {
                decorators: make_decorator_cells(&binding.decorators),
                kind: ItemCellKind::Let(FieldCell::new()),
            },
            ast::Item::Block(b) => {
                // Eagerly synthesise per-row Blocks from Item::Table
                // entries nested in this block. The `kind` is filled
                // in at view time; the labels carry the row values
                // verbatim.
                let mut synth_rows: Vec<SynthRow> = Vec::new();
                for item in &b.items {
                    if let ast::Item::Table(t) = item {
                        for r in &t.rows {
                            let synth_block = ast::Block {
                                kind: String::new(),
                                kind_ns: Vec::new(),
                                conditional: false,
                                slot_decl: None,
                                labels: r.values.clone(),
                                items: Vec::new(),
                                decorators: Vec::new(),
                                span: r.span,
                                leading_trivia: Vec::new(),
                                trailing_comment: None,
                                trailing_trivia: Vec::new(),
                            };
                            let synth_cells =
                                ItemCells::build(&ast::Item::Block(synth_block.clone()), None);
                            synth_rows.push(SynthRow {
                                field_name: t.field_name.clone(),
                                block: synth_block,
                                cells: synth_cells,
                            });
                        }
                    }
                }
                Self {
                    decorators: make_decorator_cells(&b.decorators),
                    kind: ItemCellKind::Block {
                        labels: OnceLock::new(),
                        items: b
                            .items
                            .iter()
                            .map(|item| ItemCells::build(item, base_dir))
                            .collect(),
                        schema_validation: OnceLock::new(),
                        synth_rows,
                        computed_children: OnceLock::new(),
                        expansions: OnceLock::new(),
                        typed_proj_memo: std::sync::RwLock::new(HashMap::new()),
                        has_block_imports: b
                            .items
                            .iter()
                            .any(|item| matches!(item, ast::Item::Import(_))),
                        bindable_names: std::sync::RwLock::new(HashMap::new()),
                        name_index: OnceLock::new(),
                    },
                }
            }
            ast::Item::TypeDecl(t) => Self {
                decorators: make_decorator_cells(&t.decorators),
                kind: ItemCellKind::TypeDecl {
                    field_decorators: t
                        .fields
                        .iter()
                        .map(|f| make_decorator_cells(&f.decorators))
                        .collect(),
                    field_index: OnceLock::new(),
                },
            },
            ast::Item::InterfaceDecl(i) => Self {
                decorators: make_decorator_cells(&i.decorators),
                kind: ItemCellKind::InterfaceDecl {
                    field_decorators: i
                        .fields
                        .iter()
                        .map(|f| make_decorator_cells(&f.decorators))
                        .collect(),
                },
            },
            ast::Item::UnionDecl(u) => Self {
                decorators: make_decorator_cells(&u.decorators),
                kind: ItemCellKind::UnionDecl {
                    variant_decorators: u
                        .variants
                        .iter()
                        .map(|v| make_decorator_cells(&v.decorators))
                        .collect(),
                    variant_field_decorators: u
                        .variants
                        .iter()
                        .map(|v| match &v.body {
                            ast::VariantBody::Record { fields, .. } => fields
                                .iter()
                                .map(|f| make_decorator_cells(&f.decorators))
                                .collect(),
                            _ => Vec::new(),
                        })
                        .collect(),
                },
            },
            ast::Item::SymbolSetDecl(s) => Self {
                decorators: make_decorator_cells(&s.decorators),
                kind: ItemCellKind::SymbolSetDecl {
                    symbol_decorators: s
                        .symbols
                        .iter()
                        .map(|sym| make_decorator_cells(&sym.decorators))
                        .collect(),
                },
            },
            ast::Item::NamespaceDecl(_) => Self {
                decorators: Vec::new(),
                kind: ItemCellKind::NamespaceDecl,
            },
            ast::Item::UseDecl(_) => Self {
                decorators: Vec::new(),
                kind: ItemCellKind::UseDecl,
            },
            ast::Item::Import(imp) => Self {
                decorators: Vec::new(),
                kind: ItemCellKind::Import {
                    path: imp.path.clone(),
                    path_span: imp.path_span,
                    system: imp.system,
                    base_dir: base_dir.map(Path::to_path_buf),
                    top_level: false,
                    loaded: OnceLock::new(),
                },
            },
            ast::Item::Table(_) => Self {
                decorators: Vec::new(),
                kind: ItemCellKind::Table,
            },
            ast::Item::ConnectionDecl(declaration) => Self {
                decorators: make_decorator_cells(&declaration.decorators),
                kind: ItemCellKind::ConnectionDecl,
            },
            ast::Item::Connection(_) => Self {
                decorators: Vec::new(),
                kind: ItemCellKind::Connection,
            },
        }
    }
}
