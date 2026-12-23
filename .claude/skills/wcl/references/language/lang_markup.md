# Markup literals

`name { … }` builds a tree of elements in the vocabulary `name`. The value is a `list` of the
vocabulary's nodes. wdoc declares three vocabularies: `html` (gives `list<Html>`), `css`
(gives `list<Css>`) and `xml` (gives `list<Xml>`, for an `output`). `import <wdoc.wcl>` brings
in all of them. Without a declaration in scope the
literal is an error: `no markup vocabulary 'html' is declared`.

```wcl
let nav_bar = fn(c: TemplateCtx) -> list<Html> html {
  nav {
    class = "top"
    for p in c.pages { a p.name { href = p.href } }
    if c.search { "Search" }
    ...extras(c)
  }
}
```

## Items in a body

| Item | Meaning |
| --- | --- |
| `div { … }`, `br` | Element. Braces are optional. |
| `h1 title { … }` | Element with a label: one expression between name and brace. In `html` it is the first child, as escaped text. In `css` it is the at-rule's argument. |
| `href = expr` | Attribute of the element around it. Hyphens are legal: `font-size`, `aria-label`. |
| `"text"` or `$"…${x}"` | Text. |
| `"my-tag" { … }` | Quoted element: custom element (`html`) or selector (`css`). May be interpolated. |
| `"hx-get" = expr` | Quoted attribute. Never checked. |
| `let x = expr` | Binds `x` for the items after it. No `;` needed. |
| `for x in xs { … }` | Body once per item. `none` is an empty list. |
| `if c { … } else if … else { … }` | Also `if let p = e { … }`. No branch taken → nothing. |
| `...expr` | Places a list of nodes, one node, or nothing for `none`. |

An item ends at a **new line or `;`**. `a "x" href = "/"` on one line is a parse error. Write
`a "x" { href = "/" }`.

## Attribute values

| Value | Text |
| --- | --- |
| string | as written |
| symbol | the name with `_` → `-`: `:inline_block` → `inline-block` |
| number | with its unit; `pct` → `%`; `2.0` → `2` |
| `true` / `false` | attribute with no value / attribute left out |
| `none` | attribute left out |
| list | items joined with a space; `none` items dropped |
| list of lists | groups joined with `, ` |

## Checking

`wcl check` reads every markup literal in the source, evaluated or not. It reports unknown
elements and attributes (with a suggestion), missing required attributes, content in a void
element, and wrong literal values. A computed value is checked when it is evaluated.

## Declaring a vocabulary

```wcl
@markup("ui", open = ["data_"])
union Ui {
  Element { tag: utf8  attrs: list<list<utf8>>  children: list<Ui> }
  Text    { value: utf8 }
}

@element("ui", ["panel", "row"])
type UiBox { tone: Tone?  open: bool? }

@element("ui", ["rule"], void = true)
type UiRule {}
```

`@markup(name, open?, raw_strings?, repeat?)` goes on a union:

- The `Element` variant is required, with `tag` and `children`. `attrs` takes `[name, value]`
  pairs. `label` takes the label; without the field a label becomes the first child. Any other
  field takes the attribute of its own name (`id`, `class` in `Html`).
- The `Text` variant is optional and has one field. Without it, text is an error.
- `open`: attribute prefixes that are always accepted. `raw_strings = true`: a string passes for
  any attribute type. `repeat = true`: an attribute may repeat on one element.

`@element(vocabulary, names, void?)` goes on a type and is repeatable. The fields are the
attributes. A field with no `?` is required. An element named `"*"` describes quoted elements;
without it their attributes are not checked.

Extend a vocabulary you did not write with an `@element("html", ["x_card"])` type of your own.
Your type replaces a library element of the same name.

A type with `@unit` needs a unit on every number but `0`.

## Gotchas

- **A bare word is a reference, not text.** `id = main` looks up `main`. Write `id = "main"`.
- **A brace belongs to the nearest head.** In `if x {`, `match x {`, `for a in xs {` and
  `li x {`, the `{` is not a markup literal on `x`. Inside `( )` or `[ ]` it can be again.
- The `{` must be on the same line as the name.
- `%` is an operator. Write `50pct`.
- Element and attribute names are declared with `_` and written with `-`.
- A plain `fn` body in braces is a block expression. Write `-> list<Html> html { … }`, not
  `-> list<Html> { div {} }`.
