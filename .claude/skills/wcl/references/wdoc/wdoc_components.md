# Components

A `component` declares a new block kind made of existing blocks. Use it on a page, in a
`diagram`, and inside `wf_*` frames, where **one instance is one widget**.

```wcl
component field {
  @inline(0) slot title: utf8          // first label
  slot hint:  utf8 = ""                // default → optional
  slot error: utf8?                    // optional, `none` when absent
  view {
    wf_label title                     // bare slot name as a label
    wf_input hint { width = :fill }
    if error != none { wf_label $"${error}" { class = ["error"] } }
  }
}

class error { color = "#e06c75" }

page signin {
  diagram {
    width = 300  height = 200
    wf_window "Sign in" {
      field "Email" { hint = "you@example.com" }
      field "Name"  { error = "Required" }
    }
  }
}
```

Declare it at the document root. Exactly one `view`. Older spelling, same meaning, may be mixed
in: `wdoc_component` / `wdoc_body` / `wdoc_content` / `wdoc_slot name` (untyped, unchecked) /
`wdoc_repeater { each = list  as = :x … }`.

## Slots

| Written | Means |
| --- | --- |
| `slot a: T` | Required value, checked against `T`. |
| `slot a: T?` / `slot a: T = v` | Optional. |
| `@inline(N) slot a: T` | Also filled by label number `N` of the instance. |
| `slot content: content` | Hole for the blocks nested loose in the instance. Placed with `content {}`. |
| `slot foot: content` | Hole filled by `foot { … }` in the instance. Placed with `foot {}`. |
| `content?`, `content<T>` | Optional hole; hole for one child kind or interface. |

`content {}` inside a nested instance hands this component's content on to that one.

## In a view

- Slot use: bare name as a whole label or field value (`wf_label title`, `class = [tone]`),
  `$"${title} (x)"` in text. A record field is not one name: `wf_label $"${row.name}"`.
- `if test { … } else if … { … } else { … }`. The test must be `bool`; compare an optional with
  `!= none`.
- `for x in list { … }`. `none` counts as empty; any other non-list is an error.
- `let` names a value; it sees slots and loop variables.
- `if` and `for` also work outside components: page, diagram, wireframe frame, document root,
  `nav` / `item`.

## Instances in a diagram or a frame

Accepted without a declaration: `id`, `class`, `disabled`, `x`, `y`, `width`, `height`,
`anchor_*`, `connect_points`, `theme`, `accent`, `mode`. A slot of the same name takes the field
over. Edges reach an instance by `id`, and any `wf_*` widget with an `id` inside it.

- `width` = least width, or `:fill`; `height` = least height. Both replace what the view sets.
- The view stacks top to bottom. Wrap it in a `wf_row` / `wf_grid` for another arrangement.
- `class` paint goes on the component's one widget, or on a box around a stack.
- A component of plain shapes (`rect`, …): with an `id` or a position it is one group, its
  shapes in coordinates from the group's corner; without, its shapes join the diagram. It takes
  no `width` / `height` and cannot go inside a `wf_*` frame.

On a page, `id` / `class` wrap the instance in a `<div>`; the placement fields are errors.

## The wireframe library

Shipped components. Declare one of the same name to replace it.

| Component | Label | Slots |
| --- | --- | --- |
| `wf_navbar` | title | `links: list<utf8>`, `active`, `actions { … }` |
| `wf_tabs` | — | `tabs: list<utf8>`, `active` |
| `wf_table` | — | `columns: list<utf8>`, `rows: list<list<utf8>>` |
| `wf_list_row` | title | `detail`, `icon` (`pack.name`), `actions { … }` |
| `wf_image` | caption | — ; set `width` / `height` |
| `wf_textarea` | prompt | `value`, `lines` (default 4) |
| `wf_dialog`, `dialog` | title | nested widgets are the message, `actions { … }` the buttons |

## Gotchas

- **`wcl check` does not expand.** It checks an instance written flat. One inside a `for`, an
  `if` or a `view` is checked by `wcl wdoc build`. Run both.
- **A block needs its own line, or braces.** `wf_button "A" wf_button "B"` on one line is one
  button with extra labels, and an error. Write `wf_button "A" {} wf_button "B" {}`.
- **A block's own field hides a slot of the same name from the blocks inside it.** In
  `wf_grid { columns = 3  for c in columns { … } }`, `columns` is 3. Rename with a `let` at the
  top of the view. `value = value` is fine.
- **Names are global and may not be a built-in kind.** `card`, `note`, `file` and every `wf_*`
  primitive are taken.
- **A content slot that the view never places is an error**, and so are nested blocks in an
  instance whose component has no `content` slot.
- An empty hole leaves its `wf_row` with no size, so an optional button bar costs nothing.
- Recursion: 32 levels, 100,000 generated blocks. See
  [`wdoc_data_views.md`](wdoc_data_views.md#expansion-limits).

## Related

- The widgets and their layout fields: [`wdoc_wireframe.md`](wdoc_wireframe.md).
- Components fed by data, `wdoc_instance`: [`wdoc_data_views.md`](wdoc_data_views.md).
- A drawing that needs computed geometry: [`wdoc_extending.md`](wdoc_extending.md).
