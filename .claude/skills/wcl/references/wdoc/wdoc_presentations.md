# Presentations

A presentation is a reveal.js-style slide deck. The whole site renders to **one**
`index.html`, and a bundled player navigates it by keyboard.

Slides are the site's ordinary `page` blocks. The site's `nav` arranges them into a
two-dimensional grid: each top-level item is a column, and the pages in it are the rows.

```wcl
import <wdoc.wcl>

site talk {
  default_template = :presentation
  title            = "My talk"
  theme            = :catppuccin
  nav {
    item "Intro" { pages = [title, agenda] }
    item "Main" { pages = [topic] }
  }
}

page title  { h1 "My talk" }

page agenda {
  h2 "Agenda"
  list {
    li "Why"
    li "How"
  }
}

page topic {
  h2 "Key points"
  fragment { p "Revealed on the first Space" }
  fragment { p "…then this one" }
  notes { p "Mention the benchmark numbers." }
}
```

```console
$ wcl wdoc build main.wcl --out _site
wrote 1 page
```

The build writes `_site/index.html` and `_site/_wdoc/presentation.js`. A deck of any size
reports "1 page": that is the deck file, not the slide count.

## The deck grid

The grid is the site's main [`nav`](wdoc_sites.md). A top-level item is one section (column).
Every page it links to, itself included and at any depth, is one slide of it. `pages = [a, b]`
is the short form. An unknown page is a build error. With no `nav`, every page is a section of
its own. A page the nav does not name is not in the deck, but the other targets still write it.

The section label is not drawn. A template reads it as `e.label` of `c.nav`.

## Keyboard navigation

The bundled `presentation.js` player drives the grid:

| Key | Does |
| --- | --- |
| ← / → | Move between sections. It lands on the section's top slide. |
| ↑ / ↓ | Move between the slides in the current section. |
| Space / PageDown | Step forward: reveal the next `fragment`, then advance to the next slide. |
| ⇧Space / PageUp | Step backward. |
| Home / End | The first / the last slide. |
| `s` | Toggle the speaker-notes overlay. |
| `f` | Toggle fullscreen. |

An arrow key shows the target slide with every fragment already revealed. Only the Space path
reveals fragments one at a time. The player also keeps the URL hash in step
(`#/<section>/<slide>`, both zero-based), so a slide is directly addressable.

The layout draws a progress bar, a slide counter and nav-hint arrows. The player updates all
three as you move.

## In-slide blocks

Two content blocks exist for a deck.

### `fragment` — step reveal

```wcl
fragment { p "Revealed on the first Space" }
fragment { p "…then this one" }
```

A `fragment` holds any content blocks: a paragraph, a list item, an image, a diagram. Its
children stay hidden until the presenter steps forward.

`fragment` is legal on **any** page, not only a deck. Outside a deck it is a transparent
wrapper: HTML wraps the children in `<div class="wdoc-fragment">` and shows them, and the
Markdown and PDF targets render the children in place.

### `notes` — speaker notes

```wcl
notes { p "Mention the benchmark numbers." }
```

On the presentation build, the renderer takes the notes out of the slide's visible content. It
puts them into the hidden overlay that `s` toggles.

**A `notes` block only works on a presentation site.** It is a named fill for the
`presentation` template's `notes` slot. A site whose layout declares no such slot refuses it:

```console
page `topic` fills slot `notes`, but no layout used by this site declares it
```

The `notes? { … }` conditional form does not help, because no layout used by that site declares
the slot at all. Keep deck pages on a deck site.

## How a deck behaves on the other targets

| Target | Result |
| --- | --- |
| `wcl wdoc build` | One `index.html` holding the whole deck, plus `_wdoc/presentation.js`. |
| `wcl wdoc serve` | The same build behind the watching dev server. |
| `wcl wdoc build --type markdown` | One `.md` **per page**. The deck grid disappears; a `fragment`'s children and a `notes` block's children render in place. |
| `wcl wdoc build --type pdf` | One flowed document in `nav` order, with a contents page. A `fragment`'s children render in place. |

The Markdown output of the `topic` page above:

```markdown
## Key points

Revealed on the first Space

…then this one

Mention the benchmark numbers.
```

The speaker notes are **visible** there. The deck's own overlay is the only thing
that hides them, so treat `notes` as published content on any site you also ship as Markdown
or PDF.

## The `presentation` template

`presentation` is the one built-in **collection** template. Its slot contract is what makes it
one:

```wcl
template presentation {
  slot content: content*
  slot notes:   content* = fn(c: SlotOwner) -> list<Html> []
  render = fn(c: TemplateCtx) -> list<Html>
    wdoc_presentation_layout(c)
}
```

A repeated slot (`content*`) means the renderer calls the template **once for the whole site**
rather than once per page. Two rules follow:

- A collection template must be selected by the **site**, through `default_template`. A page
  that names one in its own `template` field fails the build.
- `c.nav` holds the sections and `c.members` one `PageHandle` per page. `nav_pages([e])` is the
  slides of a section; match them to members by `name`. Placing a member handle's slot is what
  forces that page's body through the renderer, so an unplaced slide costs nothing.

### The parts

| Part | Returns |
| --- | --- |
| `wdoc_presentation_layout(c)` | The whole deck body. The template is exactly this. |
| `wdoc_part_presentation_css()` | The deck stylesheet: full-viewport slides, fragment fades, progress bar, counter, nav hints, notes overlay. |
| `wdoc_part_deck(c)` | The `<div class="deck">` slide grid. |
| `wdoc_part_deck_chrome()` | The progress bar, the counter and the nav-hint arrows. |
| `wdoc_part_presentation_player()` | The request for the bundled `presentation.js`. |

Write your own deck layout by composing them:

```wcl
template my_deck {
  slot content: content*
  slot notes:   content* = fn(c: SlotOwner) -> list<Html> []
  render = fn(c: TemplateCtx) -> list<Html>
    flatten([
      wdoc_part_presentation_css(),
      wdoc_part_deck(c),
      wdoc_part_presentation_player(),   // drop the chrome part
    ])
}
```

Drop `wdoc_part_presentation_player()` and you lose the keyboard navigation. The layout owns
its player, exactly as it owns its CSS.

## Gotchas

- The deck CSS sets `overflow: hidden` on the body. Long slide content scrolls inside its own
  slide.
- `notes` outside a presentation site is a build error, not a silent no-op.
- Fragments reveal in **source order** within a slide.

## See also

- [`wdoc_templates.md`](wdoc_templates.md) — collection templates, `TemplateCtx`, the parts.
- [`wdoc_sites.md`](wdoc_sites.md) — the `site` block and page membership.
- [`wdoc_outputs.md`](wdoc_outputs.md) — the build, Markdown and PDF targets.
