# Data views

A *data view* renders page content from a WCL **data structure** rather than from hand-written
blocks. Declare the data once; derive every card, table, chart and page from it.

These block kinds do the work. All are `@native` — their
semantics (slot binding, body expansion, iteration, reference resolution) live in Rust, not in
a WCL `lower`.

| Block | What it does |
| --- | --- |
| `component` | Declare a reusable fragment with named slots: [`wdoc_components.md`](wdoc_components.md). |
| `for` / `if` | Render a body once per element of a list, or on a condition. |
| `wdoc_instance` | Render the component named by a *value*. |
| `partial` / `collect` | Scatter tagged content; gather it somewhere else. |
| `body` / `project` | Attach content to a data record; render it by reference. |
| `type_table` / `block_reference` | Generate property tables from a schema. |

## A component over data

```wcl
component metric_card {
  @inline(0) slot label: utf8
  slot value:  f64
  slot status: utf8 = "note"
  view {
    callout label { class = [status]  body = $"Currently at **${value}%**" }
  }
}

for m in metrics {
  metric_card $"${m.name}" { value = m.pct  status = m.sev }
}
```

Slots, content holes and the rules of a view are in [`wdoc_components.md`](wdoc_components.md).
An instance has a **derived schema**: an unknown slot, a missing one and a value of the wrong type
are ordinary schema errors.

### Expansion limits

- **32 levels deep.** A component whose body instantiates itself once renders a depth marker
  in place of content past 32 levels; the build still succeeds.
- **100,000 generated blocks per expansion tree** — everything one authored instance or
  loop generates, nested components and loops included. Past it the build fails (exit 3)
  with `wcl::eval::expansion_limit`: ``expanding the `@contextual` block 'fan' exceeded the
  limit of 100000 generated blocks``. A body that instantiates itself twice doubles per level
  and hits this, not the depth cap; so does a `for` over 1,000 items nested in
  another over 1,000.

## Repeating and choosing — `for`, `if`

```wcl
for m in metrics {
  if m.pct > 80.0 {
    callout $"${m.name}" { kind = :warning }
  } else {
    p $"${m.name} is fine."
  }
}
```

The list is any expression. `none` and an empty list render nothing; another non-list is a build
error. The test must be a `bool`. The body is not checked by `wcl check`, because its names bind
only at expansion: a wrong field name on the loop variable is a **build** error.

`wdoc_repeater { each = list  as = :m … }` is the older spelling of `for`.

**One loop works at every level of a document:**

- Inside a page (or a `diagram` / `container`) its body is content blocks (or shapes).
- Inside a `wf_*` frame its body is widgets.
- **At the document root** its body is `page` blocks — one rendered page per element.
- **Inside a `nav` or an `item`** its body is `item` blocks — one nav entry per element.

```wcl
for c in containers {
  page $"cont_${c.id}" { title = c.name  h1 $"${c.name}" }
}

site docbook {
  nav {
    item "Containers" {
      for c in containers {
        item $"${c.name}" { page = $"cont_${c.id}" }
      }
    }
  }
}
```

A generated page's **route is its interpolated label**, so it must be one or more
names of `A-Za-z0-9_-` separated by `/`, and be unique within the site. Build a slug from prose with
`to_lower(replace(s, " ", "-"))`.

Components and loops compose in both directions.

### Lists of pages, and tag pages

`site_pages(kind)` answers `list<PageRef>` for the authored pages of a kind.
`page_terms(pages, of)` groups pages by a `list<utf8>`: `list<PageTerm { name, pages }>`, sorted
by name.

```wcl
let posts = reverse(sort_by(site_pages(:post), fn(p: PageRef) -> utf8 p.data.date))

page index {
  for p in posts {
    p $"${p.data.date} [${p.title}](${p.name})"
  }
}
for t in page_terms(posts, fn(p: PageRef) -> list<utf8> p.data.tags) {
  page $"tags/${t.name}" {
    for p in t.pages {
      p $"[${p.title}](${p.name})"
    }
  }
}
```

`site_pages` leaves out generated pages (the tag pages above), so a loop that makes pages can read it
without a cycle. `TemplateCtx.pages` has them.

## Render by reference — `wdoc_instance`

`wdoc_instance` renders the component named by the **value** of its `component` field, so one
loop can emit a *different* component per element:

```wcl
for row in widgets {
  wdoc_instance { component = row.kind  label = row.label  value = row.value }
}
```

The instance's like-named fields fill the target's slots, falling back to each slot's
`default`. It is `@schemaless`, so a typo in a forwarded field is dropped, not reported. A name
that is no component is a build error.

## Scatter and collect — `partial` / `collect`

```wcl
partial aside { callout "From section one" { body = "A point to collect later." } }
// … elsewhere, even in another imported file …
partial aside { callout "From section two" { body = "Another point." } }

page summary {
  collect aside                        // both bodies render here, in document order
}
```

A `partial` is **invisible where it is defined** unless `show_here = true`. The tag is a
symbol label on both blocks.

A `collect` whose tag has no `partial` is a build error.

Two limits. First, collection is **document-global but import-shallow**: it reaches the root
document and every file a *top-level* `import` pulls in. It does not reach a file imported
lazily inside a block. Second, give a collected body no `id`s — it renders somewhere else.

## Content on data records — `body` / `project`

`partial` tags content by topic. `body` attaches content to **one data record**, as a
property, without that record being a renderable block:

```wcl
@block("server")
type Server {
  @inline(0) name: identifier
  region: utf8?
  @child("body") overview: WdocAddressableBody?     // content rides on the record
}

server web01 { region = "us-east"
  body { p $"Frontend in ${region}." }              // renders nothing here
}

page fleet {
  for s in servers {
    h2 $"${s.name}"
    project { from = s.overview }                   // render THIS record's body
  }
}
```

`body` is `@by_ref`: when a record is read as data, its body slot reifies to a resolvable
*reference* rather than to inlined content. That is what makes `from = s.overview` address the
right fragment. `${…}` inside the body resolves against the owning record.

Addressing rules:

- A single `@child("body")` slot is addressed by its slot, so the body needs no name.
- A body in a `@children("body")` **list**, or one declared at the document root, is addressed
  by its `@inline(0)` label — `body intro { … }`.
- A page-scope `project` names the full path from a root field
  (`from = tuts.t1.steps.1.body`). Note `steps.1` matches the step *labelled* `1` — label
  matching, not positional indexing.
- Records carrying a body may be nested arbitrarily.

A `body` never renders where it is declared, only where it is projected. `project` also
accepts a list of references (rendering each in order) and is cycle-guarded against a body
that projects itself.

## Schema-reflected tables — `type_table` and `block_reference`

These two are ordinary components shipped in the stdlib, built on the `type_fields`,
`child_types` and `decorator_arg` reflection builtins. The docs cannot drift from the schema
because they *are* the schema.

```wcl
type_table { type = Server }
```

This renders a **Properties** table: name, type, required, description. Own fields come first,
inherited (`extends`) fields after. A type with block slots also gets a **Child blocks** table,
naming each slot, the kind it accepts, and whether it holds a list. Two decorators drive it:

- `@doc("…")` on a field supplies the description column.
- `@hidden` drops a field from the table entirely.

Function-typed fields (the `lower` hook every block carries) are dropped automatically.
"Required" is `no` when the field is optional *or* has a default.

```wcl
block_reference { type = MyDoc }
```

Walks a type's `@child` / `@children` slots and emits an `h3` naming each block kind plus its
`type_table` — a whole document vocabulary documented from one line. This is how a project that
declares its own root `@document` alongside `import <wdoc.wcl>` documents its own top-level
tags.

## The gather-field collision hazard

A `@document` schema **composes per namespace**: the effective document schema is the merge of
every `@document` type visible there. That is what lets you declare your own root `@document`
beside `import <wdoc.wcl>` and add your own top-level blocks.

The consequence: **gather-field names share one space with wdoc's.** Give your document type a
gather field named like a wdoc one — `components`, `pages`, `sites`, `bodies` — and the name
resolves ambiguously. Template iteration then breaks silently. `each = components` fails as an
unresolved reference *at build time*, and nothing points you at the collision.

Prefix your gathers (`sw_components`, `my_pages`). See
[`../language/lang_schemas.md`](../language/lang_schemas.md) for the merge rules.

## Related

- Declaring your own block types and decorators:
  [`../language/lang_schemas.md`](../language/lang_schemas.md).
- The template-level `slot` mechanism, which shares this `content` syntax but belongs to
  layouts: [`wdoc_templates.md`](wdoc_templates.md) and [`wdoc_websites.md`](wdoc_websites.md).
- Feeding a `table`'s computed `rows` from a component slot:
  [`wdoc_tables.md`](wdoc_tables.md).
