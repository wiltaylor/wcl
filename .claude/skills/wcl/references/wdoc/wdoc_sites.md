# Documents, pages and sites

A wdoc document is one `.wcl` file, plus the files it imports, that declares `page` blocks and
`site` blocks. `wcl wdoc build <entry> --out <dir>` renders it. This file covers the entry
document, the `site` block and the `page` block. It then covers the `nav`
block, and the directory the build writes.

## The entry document

An entry document opts in with one import. That import brings every wdoc block into scope:

```wcl
import <wdoc.wcl>

site handbook {
  title = "Handbook"
  nav {
    item "Getting started" { page = intro }
  }
}

page intro {
  start = true
  h1 "Getting started"
  p "wdoc renders this document to a static site."
}
```

`<wdoc.wcl>` is a **system import**. The angle brackets name the embedded standard library, not
a file on disk. Import it once in the entry document. An imported page file sees it too,
because name resolution runs across the whole document.

These tags are legal at the top level of a wdoc document:

| Tag | Holds |
| --- | --- |
| `page` | one rendered page |
| `site` | one output site |
| `template` | a custom layout |
| `kit` | a whole design in a folder, for a site to select |
| `theme`, `stylesheet`, `style`, `class` | styling |
| `inline_pattern` | a custom prose pattern |
| `iconset`, `tileset` | asset registries |
| `wdoc_component`, `wdoc_repeater`, `partial`, `body` | reusable content |

A document with **no** `site` block still builds. Each page renders bare: its blocks go
straight into `<body>`, with no template, no theme and no navigation.

## The `site` block

A `site` configures one output site. Its label is the site name:

```wcl
site docs {
  default_template = :book
  title            = "Project docs"
  theme            = :nord
  accent           = :cyan
  theme_toggle     = true
  search           = true
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| label | `identifier?` | The site name. Required once the document declares more than one site. It names the output subdirectory, so only `A-Za-z0-9_-` are legal in it, even when quoted. It is also what `page.sites` references. |
| `root` | `bool?` | `true` renders this site at `/`; the others go under `/<name>/`. At most one site may set it. |
| `kit` | `symbol?` | Names a `kit` block, which supplies defaults for the fields below. See [`wdoc_templates.md`](wdoc_templates.md#kits). |
| `default_template` | `symbol?` | `:webpage`, `:book`, `:presentation`, `:website`, or the name of your own `template`. |
| `title` | `utf8?` | Shown in the header or the sidebar, and in the browser tab as `<page title> — <site title>`. |
| `summary` | `utf8?` | A one-line description. No built-in template renders it; a template of your own can read it off the site block. |
| `lang` | `utf8?` | The language of the text (`en`). The `lang` of every page's `<html>`. |
| `base_url` | `utf8?` | Where the site is published. Only `absolute_url`, `rss` and `sitemap` read it. |
| `icon` | `utf8?` | A favicon path, resolved against the document and copied into `_wdoc/`. An `http(s)://` or `data:` URL passes through. Absent means a default WCL icon ships. |
| `stylesheets` | `list<utf8>?` | Each href becomes a `<link rel="stylesheet">` in every page head. |
| `scripts` | `list<utf8>?` | Each src becomes a deferred `<script>` in every page head. |
| `fonts` | `list<utf8>?` | The same as `stylesheets`, named for intent. |
| `assets` | `list<utf8>?` | Folders copied verbatim, and recursively, into the site output. |
| `theme_toggle` | `bool?` | Adds a light/dark toggle button. |
| `search` | `bool?` | Adds client-side full-text search. |
| `theme` | `symbol?` | Names a `theme` block. Unset means `:forge`. |
| `accent` | `symbol?` | One of `:red :orange :yellow :green :cyan :blue :purple :pink`. |
| `ui_theme`, `ui_accent`, `ui_mode` | `symbol?` | The theme for `wf_*` wireframe widgets — the look of the mocked application, separate from the document theme. Each one falls back to the document value. |

Child blocks: `nav`, any number, each with its own name ([below](#the-nav-block)), and `output`,
any number ([below](#files-beside-the-pages)).

## The `page` block

A `page` declares one rendered page. Its label becomes the output filename:

```wcl
page setup {
  title = "Setting up"
  sites = [:docs]
  h1 "Setting up"
  p "Install the toolchain first."
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| label | `identifier` | The page name. Becomes `<name>.html` or `<name>.md`. Names of `A-Za-z0-9_-` separated by `/`; quote it when it has a `/` or a `-`: `page "blog/first"` writes `blog/first.html`. The first name must not be `_wdoc`. |
| `id` | `identifier?` | An explicit HTML id on the page. |
| `title` | `utf8?` | The browser tab title. Falls back to the page name. |
| `template` | `symbol?` | Overrides the site's `default_template` for this page. |
| `sites` | `list<symbol>?` | The sites this page joins. |
| `start` | `bool?` | Marks the site's landing page. |
| `frontmatter` | child block | Free `key = value` pairs. The Markdown target emits them as a YAML header. HTML and PDF pass over them. |
| body | `ContentBlock`s | The page content. |

### Page kinds of your own

Extend `Page` to make a page kind with typed fields. It is legal wherever `page` is: the root,
a `site`, a `wdoc_repeater`.

```wcl
@block("post")
type Post extends Page {
  @default(:post) template: symbol     // the kind's own layout
  date: utf8                           // ISO text: WCL has no date type
  @default([]) tags: list<utf8>
}

post "blog/first" { date = "2026-01-02"  tags = ["news"]  title = "First"  p "Hello." }
```

One page per file plus `import "./posts/*.wcl"` makes a new file a new page. Read the fields
with `c.page.data.date` in a template and `site_pages(:post)` elsewhere
([`wdoc_data_views.md`](wdoc_data_views.md)).

### Site membership

In a **single-site** document, omit `sites` everywhere.

Once a document declares **two or more** sites, every page must name its sites. wdoc refuses an
untagged page:

```wcl
import <wdoc.wcl>

site a { default_template = :book  title = "A" }
site b { default_template = :book  title = "B" }

page orphan {
  h1 "Orphan"
}
```

```console
$ wcl wdoc build two_sites.wcl --out _site
page "orphan" declares no `sites` — in a document with more than one site every page must name the sites it belongs to (declared: :a, :b)
```

The rule exists because a site chooses the page's template. An untagged page would belong to
every site, so a site added later would re-template it without the page changing. A page that
is genuinely shared says so: `sites = [:docs, :blog]`. A name that matches no `site` block is
also a build error (`page references unknown site "nope"`).

Page names are unique **per site**, so two sites may each hold a page named `index`.

### The start page

`start = true` marks the site's landing page. The build also writes it to `index.html`, in
place of a page named `index`, and it stays reachable at its own `<name>.html`. At most one page per site may set it. With no `start`
page, a page named `index` is the landing page. A single-site build with neither writes **no**
`index.html`; only a sub-site of a multi-site build falls back to a redirect to its first page
(below).

### URLs count from the site's folder

A relative URL (`p.href`, `img/logo.png`, `_wdoc/x.js`, a `url(…)` in CSS) counts from the
site's **output folder** on every page. The build adds the `../` for a page in a folder. A URL
that starts with `./` or `../` counts from the page itself and is left alone, and so is a URL
inside a `<script>` body.

### Cross-page links

Write a Markdown-style link in any prose. The URL is the **page name**, whichever page the link is
on, never a relative path (`[x](blog/first)`):

```wcl
p "See [the setup page](setup), or jump to [the blog](blog:index)."
```

- `[text](page)` links within the current site.
- `[text](site:page)` links across sites.
- `[text](https://…)` is an external link.

A link to an unknown page is a build error, so a page rename cannot silently break navigation.

## The `nav` block

One tree of `item`s inside `site`. Every built-in template reads the unlabelled one (`main`):
`book` as its contents and reading order, `webpage` and `website` as the navbar (nested items
are dropdowns), `presentation` as slides, the PDF target as its contents page.

```wcl
site docs {
  default_template = :book
  title            = "Project docs"
  nav {
    pages = [intro]                                // one item per page, by page title
    item "Guide" { pages = [setup, first_run] }    // a grouping heading
    item "API"    { page = api }                   // own label
    item { page = "blog/first" }                   // label = the page's title
    item "Source" { href = "https://github.com/example/proj" }
  }
  nav footer {
    item "Reference" { page = api  icon = "lucide.chart-network" }
  }
}
```

| `item` field | Meaning |
| --- | --- |
| label | The text. Optional with `page` (the page's title) or `href` (the URL). |
| `page` | A page of **this** site. Checked: `nav "main" links to unknown page "x"`. |
| `href` | Any URL, unchecked. `page` wins over it. |
| `icon` | An icon name (`pack.name`). An unknown one is a warning and is left out. |
| `pages` | Pages to nest, in order, before the nested `item`s. Also on `nav` itself. |
| `item`, `wdoc_repeater` | Nested entries, to any depth. |

- No `nav` for `main`: one entry per page, in source order. An empty `nav {}`: none.
- The page title is `title`, else the first `h1`/`chapter_header`, else the first heading, else
  the name.
- `nav <name>` declares a further nav. `book` draws `nav footer` as pinned, icon-only buttons.
  A template reads any other with `nav_entries(c, :name)`. Two navs with one name are an error.

## Search

`search = true` makes the build write a per-page text index to `_wdoc/search-index.json`. It
also makes the `book`, `webpage` and `website` templates render a search box. Typing ranks
pages by title and body matches, and lists the top hits with a snippet. Enter opens the first
hit. Escape clears the box.

The widget fetches the index over HTTP. Search therefore works when a host serves the site, or
when `wcl wdoc serve` does. It does not work when you open a page directly from disk.

## Files beside the pages

An `output` block on the `site` writes one file. HTML target only.

```wcl
let posts = fn(c: SiteCtx) -> list<FeedItem>
  map(pages_of(c.pages, :post), fn(p: PageRef) -> FeedItem {
    { title: p.title, href: p.href, date: p.data.date, summary: none }
  })

site {
  title    = "Notes"
  base_url = "https://example.org/notes/"
  output "feed.xml"       { render = fn(c: SiteCtx) -> list<Xml> rss(c, posts(c)) }
  output "sitemap.xml"    { render = sitemap }
  output "api/posts.json" { render = fn(c: SiteCtx) -> list<FeedItem> posts(c) }
  output "robots.txt"     { render = fn(c: SiteCtx) -> utf8 "User-agent: *\n" }
}
```

The value `render` returns sets the format: `utf8` → as is; `list<Xml>` → XML document (exactly
one element at the top); anything else → JSON, and only for a path that ends in `.json`. Path
names use `A-Za-z0-9._-`. A path in `_wdoc/`, or one a page already uses, is an error. For an
extra HTML file write a `page`.

| Name | Meaning |
| --- | --- |
| `SiteCtx` | `title`, `summary`, `lang`, `base_url`, `favicon`, `favicon_type`, `pages`, `nav`, `navs`, `theme_toggle`, `search`, `home_href`, `home_title`. `TemplateCtx` extends it. |
| `rss(c, items)` | RSS 2.0. `FeedItem` is `{ title, href, date?, summary? }`; `date` is ISO 8601. |
| `sitemap(c)` | Every page of the site. |
| `absolute_url(c, href)` | Full address below `base_url`; an error without it. `…/index.html` → `…/`. |
| `wdoc_head_feed(href, title)` | The `<link rel="alternate">` for a feed. Return it from a template. |
| `xml { … }` | Vocabulary with the RSS, Atom and sitemap elements. Quote any other: `"media:rating" { … }`. |

## The output tree

### One site

A single site renders **flat** at the output root:

```wcl
import <wdoc.wcl>

site docs { default_template = :book  title = "Docs" }

page intro {
  start = true
  h1 "Intro"
}

page setup {
  h1 "Setting up"
}
```

```console
$ wcl wdoc build main.wcl --out _site
wrote 2 pages
```

```
_site/
  index.html          # a copy of the `start` page
  intro.html
  setup.html
  _wdoc/              # stylesheets, fonts, favicon, pages.json, bundled scripts, icon sprite
```

`_wdoc/` holds everything the pages share: the stylesheets (`wdoc.css`, `site.css` and one
`style-<name>.css` for each `style` block in use), the bundled fonts, the favicon, the page manifest
(`pages.json`: each page's name and first-heading title, in order, which `wdoc serve` checks
before a targeted rebuild) and the icon sprite. It also holds the small player scripts a page asks for —
search, terminal replay, diagram pan and zoom, the deck player. A page references that folder
by a plain relative path, so a site directory is self-contained and can move anywhere.

### Several sites

Each site gets its own directory **and its own `_wdoc/`**. One site may claim the root:

```wcl
site docs { default_template = :book     title = "Docs" }
site blog { default_template = :webpage  title = "Blog"  root = true }
```

```
_site/
  index.html          # the root site's start page
  home.html
  _wdoc/
  docs/
    index.html
    intro.html
    _wdoc/
```

With **no** `root` site, the build generates a chooser page at the output root. It links to
each site directory:

```
_site/
  index.html          # generated chooser: <a href="docs/">Docs</a>, <a href="blog/">Blog</a>
  docs/…
  blog/…
```

A sub-site with neither a `start` page nor an `index` page still gets a redirect `index.html`,
so `/<site>/` always lands somewhere.

A template on a sub-site sees a back-link to the root site (`TemplateCtx.home_href` and
`home_title`). Both are empty on the root site and in a single-site build.

## Gotchas

- Put each block on **its own line**. A second block on the same line becomes a *child* of the
  first. `li "one"  li "two"` renders one item, and `h2 "Agenda"  list { … }` fails with
  `block kind 'li' is not allowed inside 'h2'`.
- `sites` on a `page` is required in a multi-site document. `sites` on a `stylesheet`
  or a `class` is always optional. An omitted list there means every
  site.
- `assets` copies a folder verbatim, so it also takes an externally-built bundle — a Vite or a
  webpack `dist/`. Reference the copied files by their output path.
- wdoc emits the `stylesheets` / `scripts` / `fonts` hrefs verbatim. It does not rewrite them,
  so a copied asset, a shipped `file` and a URL all link the same way. Only the class lint
  looks behind one, reading a stylesheet that lands in the output folder.

## See also

- [`wdoc_templates.md`](wdoc_templates.md) — what a template does with `nav` and the
  page content, and how to write your own.
- [`wdoc_outputs.md`](wdoc_outputs.md) — the `build`, `serve`, `pdf` and `markdown` targets.
- [`wdoc_styling.md`](wdoc_styling.md) — `theme`, `accent` and the `class` system.
