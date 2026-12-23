# Templates and layouts

A template wraps a page's content in a surrounding layout. It is a WCL **function** from a
`TemplateCtx` to a list of HTML fundamentals, and the result becomes the page `<body>`. The
renderer still emits the `<head>` and the stylesheet.

There is no template language and no front matter. A template is a block that holds a function,
and `html { … }` writes the elements the function returns:

```wcl
template blog {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    header { h1 c.title }
    nav { for p in c.pages { a p.name { href = p.href } } }
    main { ...slot(c, :content) }
  }
}
```

## Selecting a template

A site sets `default_template`. A page may override it with `template`:

```wcl
site docs { default_template = :book  title = "Docs" }

page intro { h1 "Intro" }                     // book
page bare  { template = :webpage  h1 "Bare" } // webpage
```

With neither field set, a page renders bare: its blocks go straight into `<body>`.

## The built-in templates

| Symbol | Shape | Reads |
| --- | --- | --- |
| `:webpage` | A site header, a sticky top navbar, and a reading card. | the main `nav`, as a menu |
| `:book` | A fixed left sidebar with a nested chapter tree, a reading column, an "on this page" rail, and previous/next pagination. | the main `nav`, as contents; `nav footer` |
| `:website` | A slot-driven marketing shell: sticky header, `banner`, `hero`, content plus `sidebar`, `footer`. | the main `nav`, as a menu |
| `:presentation` | A slide deck rendered as one `index.html`. | the main `nav`, as slides |

On a narrow screen `:book` folds its sidebar into a top bar with a "Contents" button.

All four are ordinary `template` blocks in the standard library, each a composition of the
public parts listed below, so you can call, extend or rebuild any of them.

## Page templates and collection templates

A template's **slot declarations** decide which of two shapes it has.

- A **page template** declares no repeated slot. The renderer calls it once per page, and each
  page becomes its own `<name>.html`. `:webpage`, `:book` and `:website` are page templates.
- A **collection template** declares the reserved slot repeated: `slot content: content*`. The
  renderer calls it once for the whole site and writes one `index.html`. `:presentation` is the
  only built-in one. A `*` on any other slot, with `content` unrepeated, does not make a
  collection; each page must fill that slot as if it were required.

Collection-ness comes from the slot contract, never from the template's name.

Two rules follow from that:

- A collection template must be selected by the **site** (`default_template`). A page that
  names one in its own `template` field fails the build.
- The `site` fills a collection template's **non-repeated** slots, from loose content blocks
  inside the `site` block. Each member page fills the **repeated** slots.

So the slots have two owners, and each is read from its own handle:

| Slot | Filled by | Read with |
| --- | --- | --- |
| repeated (`content*`) | each member page | `slot(m, :name)` for each `m` in `c.members` |
| unrepeated | the `site` | `slot(c, :name)` |

```wcl
render = fn(c: TemplateCtx) -> list<Html> html {
  ...slot(c, :intro)
  for m in c.members { ...slot(m, :content) }
}
```

Reading a slot from the wrong owner stops the build, naming the right one:

```console
× '__wdoc_slot': slot `content` is repeated, so each member page fills its own and the template context has none; read it from a member: `slot(m, :content)` for each `m` in `c.members`
× '__wdoc_slot': slot `intro` is filled by the site, not by each member page; read it from the template context: `slot(c, :intro)`
```

``template references slot `x` but does not declare it`` means what it says: no `slot x`
declaration on the template at all.

## Slots

A `slot` declaration names a content hole the layout can place:

```wcl
template site_main {
  slot content: content                                       // required
  slot hero:    content?                                      // optional
  slot shapes:  content<SvgBlock>                             // restricted to a block type
  slot footer:  content = fn(c: SlotOwner) -> list<Html> [txt(c.title)]   // with a fallback
  render = fn(c: TemplateCtx) -> list<Html> …
}
```

| Form | Meaning |
| --- | --- |
| `slot n: content` | Required. Every page must fill it. |
| `slot n: content?` | Optional. An unfilled slot renders nothing. |
| `slot n: content*` | Repeated. Declaring one makes the template a collection template. |
| `slot n: content<Kind>` | Only blocks of `Kind` may fill it. Anything else is a build error. |
| `slot n: content = fn(c: SlotOwner) -> list<Html> …` | A fallback, used when the slot is unfilled. |

A page that leaves a required slot unfilled stops the build:

```console
page `index`: required slot `lede` is unfilled for template `shell`
```

A page fills a named slot with a **bare block of the same name**:

```wcl
page index {
  hero {
    h1 "Build something great"
  }
  h2 "About"                 // loose blocks fill the reserved `content` slot
  p "Everything outside a named fill lands in `content`."
}
```

`content` is the **reserved** slot name. Every loose page block goes there implicitly, and the
slot must be declared with a `content` type.

Place a slot from the layout with `slot(c, :name)`. Ask whether a page filled it with
`slot_filled(c, :name)` (a `bool`). `slot_blocks(c, :name)` returns the raw handles. Guard the
element around an optional slot, or an empty box reaches the page:

```wcl
if slot_filled(c, :sidebar) { aside { ...slot(c, :sidebar) } }
```

Filling a slot that no layout on this site declares is a build error:

```console
page `topic` fills slot `notes`, but no layout used by this site declares it
```

The conditional form `name? { … }` drops the fill in one case only. **Some** layout used by
this site must declare the slot, while the **selected** template does not. That is the case
where a page overrides `template` and loses a slot. It does not silence a slot that no layout
on the site declares.

## The template context

`render` receives one `TemplateCtx`:

| Field | Type | Holds |
| --- | --- | --- |
| `content` | `list<BlockHandle>` | The page's authored block tree, read-only and typed. |
| `slots` | `list<TemplateSlot>` | The resolved slots. Read them through `slot` / `slot_blocks`. |
| `title` | `utf8` | The site title. |
| `owner` | `utf8?` | The owning member, for a collection template. |
| `page_name` | `utf8` | The current page's name. |
| `pages` | `list<PageRef>` | Every page in this site, in source order, generated pages included. |
| `page` | `PageRef?` | The current page, as in `pages`. `none` in a collection template. |
| `members` | `list<PageHandle>` | The lazily rendered member pages. Non-empty only for a collection template. |
| `href` | `utf8` | The current page's output file. Empty in a collection template. |
| `nav` | `list<NavEntry>` | The site's main `nav`; one entry per page when it declares none. |
| `navs` | `list<Navigation>` | Every nav. Read one with `nav_entries(c, :footer)` (`[]` when undeclared). |
| `theme_toggle` | `bool` | The site's `theme_toggle` flag. |
| `search` | `bool` | The site's `search` flag. |
| `home_href` | `utf8` | A relative href back to the root site. Empty on the root and in a single-site build. |
| `home_title` | `utf8` | The root site's title, for the back-link text. |
| `head_title` | `utf8` | `<page title> — <site title>`, for `<title>`. |
| `summary`, `lang`, `base_url` | `utf8?` | The site's fields. |
| `favicon`, `favicon_type` | `utf8` | The icon's address and its media type (empty for none). |

`NavEntry` is `{ label, href, page, icon, children }`. `href` is empty for an entry that only
groups; `page` is a `PageRef?`; `icon` is a name for `icon(e.icon, [])`, empty for none.
Helpers: `nav_current(c, e)` (this page?), `nav_pages(entries)` (every linked `PageRef`, in
reading order), `nav_entries(c, name)`.

`PageRef` is `{ name, href, title, kind, data }`. `title` falls back to the first heading, then
the name. `data` is the page block, so a field of a [page kind](wdoc_sites.md) is
`c.page.data.date`. Helpers: `pages_of(c.pages, :post)`, `page_after(list, p)` /
`page_before(list, p)` (`none` at the ends), `page_terms(list, of)`.

### Authored blocks are handles, not HTML

`c.content` is **not** pre-rendered markup. Each `BlockHandle` carries:

| Field | Holds |
| --- | --- |
| `kind` | The block kind, as a string (`"h2"`, `"callout"`, …). |
| `block` | The concrete authored value. An `h1` stays an `H1`. |
| `children` | The same shape, recursively. |
| `handle` | Opaque renderer identity. |

A template may query, filter and reorder handles, then place them with `wdoc_blocks(handles)`
(or the long form `Html::Blocks { blocks: handles }`). The renderer resolves a placement only
**after** the template function returns. A template never renders or mutates a block itself.

### `page_metadata(c)`

`page_metadata(c)` returns a `PageMetadata` for the current page:

| Field | Holds |
| --- | --- |
| `reading_order` | The main nav flattened to linked entries. |
| `previous`, `current`, `next` | The neighbouring `NavEntry`s. `none` at either end, and when the page is not in the nav. |
| `current_href` | The current page's href. |
| `active_path` | The nav entries from the top down to `current`. |
| `headings` | The page's own h2/h3 headings as `OnPageHeading { level, id, title, number }`. |

The builtin indexes the site's main nav **once** and memoises it. It never evaluates another
page's body, so calling it in several parts costs nothing extra.

## The public parts

You rarely build a layout from raw fundamentals. The standard library exposes its own chrome as
composable **parts**. Each one returns `list<Html>`. Place one in `html { … }` with `...`.

Shared:

| Part | Returns |
| --- | --- |
| `wdoc_part_head(c)` | Contents of `<head>` for a [whole-page template](#returning-the-whole-page). |
| `wdoc_part_styles()` | Only the stylesheet links, for the same. |
| `wdoc_part_search_box(enabled)` | The search box and its stylesheet. Empty when `enabled` is false. |
| `wdoc_part_theme_toggle(enabled)` | The light/dark toggle button and its one-time script. |
| `wdoc_part_home_link(c, cls)` | The back-to-root link for a sub-site. Empty otherwise. |
| `wdoc_part_nav_label(e)` | A nav entry's icon, if any, and its label. |
| `wdoc_part_menu_tree(c)` | The main nav as `<ul class="menu">` with dropdowns, and its stylesheet. |
| `wdoc_part_menu_entries(c, entries)` | The same list from entries you choose. No stylesheet: add `...css_style(:wdoc_menu_css)` when `wdoc_part_menu_tree` is not on the page. |
| `wdoc_part_menu_script(c)` | The one-time dropdown-toggle script. Empty when no entry has children. |

Webpage:

| Part | Returns |
| --- | --- |
| `wdoc_webpage_layout(c)` | The whole `webpage` body. The template is exactly this. |
| `wdoc_part_webpage_css()` | The header / nav / content-card stylesheet. |
| `wdoc_part_header(c)` | The site-title `<header class="site-header">`. |
| `wdoc_part_navbar(c)` | The `<nav class="site-nav">`: back-link, search box, and the menu. |
| `wdoc_part_content(c)` | The `content` slot inside `<main class="site-main">`. |

Book:

| Part | Returns |
| --- | --- |
| `wdoc_book_layout(c)` | The whole `book` body. |
| `wdoc_part_book_css()` | The sidebar / TOC / reading-column stylesheet. |
| `wdoc_part_sidebar(c)` | The fixed `<nav class="book-sidebar">`: title, back-link, search, toggle, TOC, footer buttons, scroll script. |
| `wdoc_part_sidebar_footer(c)` | The pinned footer buttons alone. Empty with no `nav footer`. |
| `wdoc_part_book_content(c)` | The reading column `<main>` plus the previous/next pagination. |
| `wdoc_part_book_rail(c)` | The right-hand "on this page" rail. Empty on a page with no h2/h3. |
| `wdoc_part_toc_tree(c)` | The nested `<ul class="book-toc">` alone. |
| `wdoc_part_pagenav(c)` | The previous/next links alone. |

Four of those parts also have a `_with_metadata` twin: `wdoc_part_sidebar_with_metadata(c, m)`,
`wdoc_part_book_content_with_metadata(c, m)`, `wdoc_part_book_rail_with_metadata(m)` and
`wdoc_part_pagenav_with_metadata(m)`. Call
`page_metadata(c)` once. Then pass the result to each twin you use.

Website and presentation parts have their own references:
[`wdoc_websites.md`](wdoc_websites.md), [`wdoc_presentations.md`](wdoc_presentations.md).

## Two ways to reuse a built-in

**Extend it.** Call the layout wholesale and append your own chrome:

```wcl
template blog {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    ...wdoc_webpage_layout(c)
    footer "© 2026 — built with wdoc" { class = "site-footer" }
  }
}

site myblog { default_template = :blog  title = "My blog" }
```

**Rebuild it from parts.** Copy the layout's body and swap one part. Omit a part to drop that
region:

```wcl
template app_home {
  slot content: content
  slot hero: content?
  render = fn(c: TemplateCtx) -> list<Html> html {
    ...wdoc_part_webpage_css()                       // keep the stdlib styling
    header { class = "hero"; ...slot(c, :hero) }     // a hero instead of wdoc_part_header
    ...wdoc_part_navbar(c)                           // reuse the stdlib nav
    ...wdoc_part_content(c)                          // the standard content <main>
  }
}
```

## Kits

A **kit** is a folder with one design: templates, styles, a theme, components and their files. A
file with a `kit` block marks the folder. The document imports it, and a site selects it.

```wcl
// kits/acme/kit.wcl
import <wdoc.wcl>
kit acme {
  default_template = :acme
  theme            = :nord
  assets           = ["static"]            // relative to the kit's folder
  stylesheets      = ["static/print.css"]  // an href, relative to the output
}
template acme { … }
style "acme" { rules = css { … } }

// main.wcl
import <wdoc.wcl>
import "./kits/acme/kit.wcl"
site { kit = :acme  title = "Field notes" }
```

| `kit` field | With the same field on the `site` |
| --- | --- |
| label (`identifier`) | the name `kit = :name` selects |
| `default_template`, `theme`, `accent` (`symbol?`), `theme_toggle`, `search` (`bool?`) | the site's value wins |
| `stylesheets`, `scripts`, `fonts` (`list<utf8>?`) | both, the kit's first |
| `assets` (`list<utf8>?`) | both; the site's file wins on the same path |
| `output` blocks | both; the site's wins on the same path |

- Everything declared in the kit's folder belongs to the kit. **Rank: document, then kit, then
  library**, for templates, styles, rules and `let` functions. To change one piece, declare the
  same name in the document.
- A site that does not select the kit gets none of its rules or templates. A site selects one.
- `wcl init blog` writes a complete kit: the `kit` block, a `post` page kind, layouts, CSS, a feed.
- Errors: `unknown kit "x" (declared: …)`, `the kit "x" is declared more than once`, and
  ``template "acme" belongs to the kit "acme"; select it with `kit = :acme` on the site``.

## Writing HTML with `html { … }`

Where no part fits, write the elements. [`lang_markup.md`](../language/lang_markup.md) has the
syntax. What is particular to `html`:

- **Text is escaped.** A label (`h1 c.title`) and a bare string (`"text"`) are plain text. For
  inline patterns write `p inl("**bold**")`. For ready-made markup write `...[raw(svg)]`.
- **Place any `list<Html>` with `...`**: `...slot(c, :content)`, `...wdoc_part_navbar(c)`,
  `...css_style(:mine)`.
- **Elements**: every current HTML element, plus the SVG elements `svg`, `g`, `path`, `circle`,
  `ellipse`, `line`, `polyline`, `polygon`, `rect`, `text`, `tspan`, `defs`, `use`, `symbol`
  and more. Any other tag goes in quotes: `"my-widget" { … }`, unchecked.
- **Attributes**: each element's own, plus the global ones (`id`, `class`, `style`, `title`,
  `role`, `hidden`, `onclick`, …). `data-*` and `aria-*` always pass. A quoted name is never
  checked.
- **Required attributes**: `img` needs `src` and `alt`, `link` needs `rel`, `track`
  needs `src`.
- `class` is a string or a list: `class = ["card", if on { "current" }]`.
- Void elements (`br`, `img`, `input`, …) take no content and get no end tag.

An attribute the build does not know, or a wrong keyword, stops the build with a suggestion.

## Returning the whole page

A `render` that returns **one `html` element** (heads and `css_style` beside it do not count) is
the whole document. wdoc adds `<!DOCTYPE html>`, a link for each `css_style` in use, and the
player scripts before `</body>`. Everything else is yours to place:

```wcl
render = fn(c: TemplateCtx) -> list<Html> html {
  html {
    lang = c.lang
    head { ...wdoc_part_head(c) }
    body { class = "wdoc-body"; ...slot(c, :content) }
  }
}
```

Without `wdoc_part_head(c)` or `wdoc_part_styles()` the page gets no wdoc CSS, theme or
`site.stylesheets`. Any other template gets charset, viewport, title, icon and stylesheets from
wdoc; a `head { … }` at the top level adds to them.

## The `el` constructor family

`html { … }` gives a list. To build **one** `Html`, or an element whose tag is computed, call a
constructor. Each one is exactly its long form with the field names dropped:

```wcl
el("div", ["book-toc-row"], kids)
Html::Element { tag: "div", class: ["book-toc-row"], children: kids }
```

| Constructor | Builds |
| --- | --- |
| `el(tag, cls, kids)` | `<tag class>children</tag>` — the common shape. |
| `ela(tag, cls, attrs, kids)` | The same, with attributes: a list of `[name, value]` pairs. |
| `eli(tag, id, cls, kids)` | The same, with an explicit HTML id. |
| `txt(text)` | Plain text, **escaped**, no inline patterns. Use it for a title or label. |
| `raw(html)` | Verbatim, pre-rendered HTML. **Not escaped.** |
| `css_style(:name)` | Links the stylesheet of a named top-level `style` block in `<head>`. Its place in the tree has no effect. An unknown name is a `warning:`. |
| `inl(text)` | An inline prose run, fed through the inline-pattern engine. |
| `icon(name, cls)` | An icon from a declared `iconset` or a built-in pack. |
| `para(cls, spans)` | A `<p>` of inline-patterned spans. |
| `wdoc_blocks(handles)` | Typed placement of authored block handles. |

There are three element constructors rather than one because a WCL parameter list is fixed at
declaration. The language has neither default nor named arguments, so every call fills every
parameter, and `id` and `attrs` each need a name of their own.

An `attrs` name must match `[A-Za-z0-9_:-]+`. Any other name (`"bad name"`, `"x>y"`) is dropped
with a `warning:`, and the build still exits 0. A URL attribute (`href`, `src`, `xlink:href`,
`action`, `formaction`, `poster`) keeps its value only when the scheme is `http`, `https`,
`mailto`, `tel` or none. `src` and `poster` also take `data:image/`. A value that fails is
dropped with a `warning:`.

An empty `class` or `attrs` list emits no attribute at all. `el("li", [], kids)` renders `<li>`,
so passing `[]` costs nothing over omitting the field. An optional field goes straight in:
`el("p", t.class, kids)` with `t.class` unset renders as an omitted `class`.

**`ela` and `eli` take the same number of arguments**, so arity cannot separate them; the
parameter types do. `cls` is `list<utf8>?` (all three) and `id` is `identifier?` (`eli`), so an
unset optional field passes straight in as `none`. `eli` handed `ela`'s arguments fails with
`argument 2 ('id') of 'eli' expects identifier?, got list`; `ela` handed `eli`'s fails with
`argument 2 ('cls') of 'ela' expects list<utf8>?, got utf8`.

The family covers the HTML **element** vocabulary only. `Svg` shapes and the semantic content
IR keep the named-field record literal, because they are field-shaped. A call checks argument
types, but transposing two of a shape's interchangeable `f64`s still type-checks, and would
render silently wrong where a record names each field.

Write the long form for anything the family does not name. That covers an element carrying both
an id and attrs, a `Paragraph` with an id, a `Head`, a `Table`, a `Highlighted` and a `Math`.

## Gotchas

- **Parts resolve by bare name.** The parts, the `el` family and `page_metadata` are plain
  names reached through `import <wdoc.wcl>`. They are not `wdoc::`-qualified. Name your own
  `let`s clear of those families — a `let` called `wdoc_part_*`, `wdoc_*_layout`, `el`, `ela`,
  `eli`, `raw`, `txt`, `inl`, `icon` or `para` replaces the standard-library one **everywhere**,
  inside the library too, in any import order. That is also how you override a part on purpose.
- **Your `template` replaces the library's of the same name**, in any import order. Two of your
  own with one name fail the build (`declared more than once`), and so does a template with no
  `render`.
- `h1 "<b>x</b>"` in `html { … }` prints the tags as text. Use `...[raw("<b>x</b>")]`.
- A raw heredoc's closing delimiter must sit **alone on its line**. `HTML ) ],` on one line is
  an unterminated heredoc.
- Keep `content*` for a layout you mean to be a collection template. It converts a page
  layout into one, which changes how the whole site builds.
- A render error raised inside the library (`slot`, a part, a stdlib `lower`) is reported at
  **your** block first (``in this `template` ``, ``in this `sequence_diagram` ``), with the
  library line that raised it attached below. Fix your block, not the library file.
- `render` must return `list<Html>`, not `list<Content>`. The two vocabularies both declare a
  `Paragraph` and a `Table`; a template speaks the HTML one.

## See also

- [`wdoc_websites.md`](wdoc_websites.md) — named slots, head assets and the `:website` layout.
- [`wdoc_presentations.md`](wdoc_presentations.md) — the one built-in collection template.
- [`wdoc_sites.md`](wdoc_sites.md) — the `nav` blocks a template
  reads.
- [`../language/lang_markup.md`](../language/lang_markup.md) — the `html { … }` syntax.
- [`wdoc_styling.md`](wdoc_styling.md) — `css { … }`, and the `style` blocks `css_style(:name)` renders.
