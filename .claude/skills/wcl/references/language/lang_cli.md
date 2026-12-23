# The CLI

`wcl` is one binary with eleven commands. Nine read or rewrite a document — `parse`, `check`,
`eval` (aliased `get`), `set`, `fmt`, `diff`, `init`, `repl` and `lsp`. Two sit under
`wcl wdoc`: `build` renders a document to a website, a PDF or a folder of Markdown depending on
`--type`, and `serve` runs a dev server. This file covers all of them: what each one takes,
every flag it accepts, and what it prints.

## One binary, one document model

Most commands name a `<file>`. That file is the **entry document**: `wcl` parses it, follows
its imports, and works on the result. The exceptions: `lsp` takes no file, `init` takes a
template and a destination, and `repl`'s file is optional. Nothing is configured outside the
file — no project file, no lockfile, no `wcl.toml`.

Every command opens a document the same way. Disk imports resolve relative to the importing
file, and system imports (`import <wdoc.wcl>`) resolve against the embedded wdoc standard
library. The CLI does **not** read a document's imports to decide whether it is "a wdoc
document": every open carries the wdoc registry and environment. So `wcl check` validates a
wdoc document as thoroughly as `wcl wdoc build` does.

Two flags work before any command: `--version` and `--help`. `wcl <command> --help` prints
the detail for one command.

## Exit codes

Seven codes, meaning the same thing in every command.

| Code | Name | Means |
| --- | --- | --- |
| 0 | OK | The command did what it was asked. `--help` and `--version` too (they print to stdout). |
| 1 | Parse | The source did not parse. Also `wcl check` (with or without `--eval`) when an in-block import it loaded failed to open: missing, unparseable, or a declaration the open-time checks refuse (`wcl::eval::import_failed`). Outranks 2 and 3. |
| 2 | Schema | The document parsed, but it violates its own schema. Outranks 3 in `wcl check --eval`. |
| 3 | Eval | Evaluation failed — an unresolved name, a type mismatch, a path resolving to nothing, a refused block. Also `wcl parse` when any value in the tree failed, and `wcl check --eval` when a value failed and no schema is violated. |
| 4 | I/O | A file could not be read or written: the input is missing, unreadable or not UTF-8 (every command), or writing output, copying an asset or reaching the disk failed. |
| 5 | Differs | Only `wcl diff --exit-code`: the documents differ. |
| 64 | Usage | The command line was wrong (`EX_USAGE`). |

What counts as usage (64): an unknown command or flag, a missing argument, no subcommand
at all, `--page-size` without `--type pdf`, `fmt --in-place -`, `init` with no template,
a `-D` with no `=`, and a `WCL_PROFILE` value other than `1`/`true`/`0`/`false`/empty.

Exceptions to "same code everywhere": an interactive `wcl repl` always exits 0, and
`wcl wdoc serve` keeps serving after a failed initial build.

Diagnostics go to **stderr**, results to **stdout**.

A closed stdout or stderr (`| head`, a reader that quits) is **not** an error: `wcl` stops
writing and exits **0**, never 141 and never a panic, on every platform. Any other write
failure (full disk) exits 4. Gotcha: this outranks the verdict, so
`wcl check bad.wcl 2>&1 | head -1` exits 0 even though the file fails. Take the exit code with
the output sent to a file or `/dev/null`, never through a reader that stops early.

## `wcl parse`

```console
$ wcl parse <file>
```

| Argument | Meaning |
| --- | --- |
| `<file>` | Path to a WCL source file. |

Parses, forces every field, and prints the evaluated document tree — what the document
*became*, not what you typed.

```console
$ wcl parse inventory.wcl
...
owner = "platform"
service web {
  port = 8080u32
  region = "us-east-1"
}
```

`parse` prints **everything in scope**, including the language's own decorator declarations
(`@block`, `@children`, `@inline`, …) and the `std` unit types. Your items follow them in
source order; pipe through `tail` when you want only the data.

A value that fails to evaluate prints as `<error: …>` in the tree; its diagnostic goes to
stderr, a count line follows, and the exit code is 3. Check the exit code before trusting a
piped tree — stdout looks complete either way.

```console
$ wcl parse split.wcl 2>/dev/null | tail -1
each = <error: operator '/' cannot divide by zero>
$ wcl parse split.wcl >/dev/null
wcl::eval::arithmetic

  × operator '/' cannot divide by zero

split.wcl: 1 evaluation error
$ echo $?
3
```

Values inside a template body — the children of a `@contextual` block such as
`wdoc_repeater`, and the body of a `@declares_kind` declarer such as a component's
`wdoc_body` — print as `<deferred: …>` and do not count: their names bind only at
expansion.

## `wcl check`

```console
$ wcl check <file> [--json] [--eval]
```

| Argument | Meaning |
| --- | --- |
| `<file>` | Path to a WCL source file, or `-` to read stdin (relative imports then resolve against the current directory). |
| `--json` | Emit a JSON result object on stdout instead of diagnostics. Exit codes do not change. |
| `--eval` | Evaluate every field and fail on evaluation errors (exit 3). Off by default. |

Runs the parser **and** the schema validator. On success it prints `OK`. Without `--eval` it
does **not** report a field that fails to evaluate: `n = error("boom")` or a failing `assert`
passes with `OK`, exit 0.

```console
$ wcl check sch.wcl
wcl::eval::schema_violation

  × top-level field 'zone' is not declared by @document schema 'C'
   ╭─[sch.wcl:7:1]
 6 │ owner = "ops"
 7 │ zone = "eu"
   · ─────┬─────
   ·      ╰── schema violation
   ╰────

sch.wcl: 1 schema violation
$ echo $?
2
```

`--json` always carries the same four keys, so a consumer never branches on success:

```console
$ wcl check sch.wcl --json
{
  "errors": [
    {
      "code": "wcl::eval::schema_violation",
      "file": "sch.wcl",
      "length": 11,
      "message": "top-level field 'zone' is not declared by @document schema 'C'",
      "offset": 50
    }
  ],
  "file": "sch.wcl",
  "ok": false,
  "warnings": []
}
```

Per-error keys: `code`, `message`, `offset` / `length` (byte span; absent when there is no
place, e.g. an unreadable file) and `file` — the file the span counts into. An error inside an
imported file names **that** file by its resolved absolute path, not the one checked; the
top-level `file` is always the argument (or `<stdin>`). `file` is absent only for an error with
no source (a library-synthesised declaration). Warnings carry the same keys.

`check` reads stdin when the file is
`-`, so `cat generated.wcl | wcl check -` validates a document never written to disk. `fmt -`
does the same, and `repl` reads its expressions from stdin when it is not a TTY.

### `--eval`: fail on evaluation errors

`--eval` forces every field, label, decorator argument and table row, imports included, and
reports each failure the way `wcl parse` does, then a `<file>: N evaluation error(s)` line. Use
it when validation lives in fields (an `assert`), and in CI.

```console
$ wcl check split.wcl
OK
$ wcl check split.wcl --eval
wcl::eval::arithmetic

  × operator '/' cannot divide by zero
    ╭─[split.wcl:10:8]
  9 │ parts = 0u32
 10 │ each = total / parts
    ·        ──────┬──────
    ·              ╰── no result for these operands
    ╰────

split.wcl: 1 evaluation error
$ echo $?
3
```

- Exit: 1 if any in-block import failed to load, else 2 if any schema violation, else 3 if any
  evaluation error, else 0 with `OK`. Import errors print first (`N import error(s)`), then
  violations (`N schema violation(s)`), then evaluation errors. Forcing loads the in-block imports
  of `@schemaless` blocks too, which plain `check` never enters.
- Each failure is reported once. A field failing *because* it violates the schema is the
  violation, not a second evaluation error. A field that only reads a failing one (`b = a`) is
  not reported again.
- A violation only forcing reveals (a record no union variant matches, `wcl::eval::schema_violation`)
  counts as a schema violation: exit 2.
- `--json`: evaluation errors join `errors[]`. Tell them apart by `code`:
  `wcl::eval::schema_violation` is always a violation; any other `wcl::eval::*` is an
  evaluation error (`wcl::eval::arithmetic`, `wcl::eval::user_error` for `assert`/`error`, …).
- Not forced: template bodies — children of a `@contextual` block (`wdoc_repeater`) and a
  `@declares_kind` body (a component's `wdoc_body`). Same rule as `parse`'s `<deferred: …>`.
- Works with stdin: `cat generated.wcl | wcl check - --eval`.
- Library: `Document::eval_diagnostics()` / `eval_errors()` (see
  [`lang_evaluation.md`](lang_evaluation.md)).

A file that does not parse exits 1 with **every** syntax error, not just the first (capped at
100). In `--json` each is its own `errors` entry, all with code `wcl::parse`:

```console
$ wcl check typos.wcl --json
{
  "errors": [
    {
      "code": "wcl::parse",
      "file": "typos.wcl",
      "length": 1,
      "message": "expected value, found '='",
      "offset": 92
    },
    {
      "code": "wcl::parse",
      "file": "typos.wcl",
      "length": 3,
      "message": "expected ',' or ']' in list literal, found string",
      "offset": 119
    }
  ],
  "file": "typos.wcl",
  "ok": false,
  "warnings": []
}
```

## `wcl eval` and `wcl get`

`get` is an alias for `eval`. Same command.

```console
$ wcl get  <file> <path> [--json]
$ wcl eval <file> <path> [--json]
```

| Argument | Meaning |
| --- | --- |
| `<file>` | Path to a WCL source file. |
| `<path>` | Dotted path, resolved from the document root. |
| `--json` | Print the value as JSON instead of the WCL display form. A function value becomes `null`. |

A path walks the tree `wcl parse` prints: a field, a gather field, a block label, a nested
block, a field on it.

```console
$ wcl get inventory.wcl owner
"platform"
$ wcl get inventory.wcl services.web.port
8080u32
```

The output is the **WCL display form**, not JSON: a string keeps its quotes and a number keeps
its type suffix. A path goes on past a field holding a record (`meta.region`) and through a
`&T` field naming a block (`services.web.upstream.host` reads the target block's `host`; the
reference alone prints `&services.api<block>`). Only what the document model exposes is
addressable. A `let` item is not, since it is not document data, and a table row is not, since
it has no name and no label.

A path that resolves to nothing exits 3 and suggests a near name:

```console
$ wcl get inventory.wcl services.web.prot
no such path: services.web.prot
did you mean: service?
```

A path that resolves to a **block** is an error, because a block is not a leaf:

```console
$ wcl get inventory.wcl services.web --json
wcl::eval::not_a_leaf

  × cannot evaluate block as a leaf value
```

`--json` is the form to pipe:

```console
$ wcl get inventory.wcl services.web.port --json
8080
```

JSON drops the `u32` suffix and the unit on a value like `512MiB` (already the number
536870912 by then). Read the WCL form when the type matters; the JSON when the number does.

Three commands answer three questions: `check` — *is this valid?*; `parse` — *what is in it?*;
`get` — *what is this one value?*

Setting `WCL_PROFILE=1` in the environment answers a fourth — *why is it slow?* — by printing
the evaluation call tree as JSON on stderr. It is a debug switch for `wcl` itself rather than a
command-line flag, so it does not appear in `--help`; `1`/`true` turn it on, `0`/`false`/unset
turn it off, and any other value is an error.

## `wcl set`

```console
$ wcl set <file> <path> <value>
```

| Argument | Meaning |
| --- | --- |
| `<file>` | Entry document. Imports are followed. |
| `<path>` | Dotted path to the field whose value is replaced. |
| `<value>` | The new value, written as a WCL **expression**. |

```console
$ wcl set inventory.wcl services.web.port 9090u32
updated services.web.port in inventory.wcl
```

`set` is the edit path, not the evaluation path: it works on the syntax tree, so comments,
blank-line groupings and layout all survive. The value is an expression, so the shell and WCL
both want a say in the quoting:

```console
$ wcl set inventory.wcl owner '"infrastructure"'
$ wcl set inventory.wcl services.web.port 9090u32
$ wcl set site.wcl accent :gold
$ wcl set site.wcl tags '[:a, :b]'
```

Two behaviours to know before scripting it:

- **`set` follows imports.** When `<path>` resolves through an import, `set` edits the file
  that *declares* the field, which need not be the file you named. The message says which.
- **`set` does not validate.** It re-parses its own output before writing atomically, so it
  cannot leave a broken file behind. It does not run the schema. A `set` that violates a `@min`,
  or writes a `utf8` where a `u32` is declared, is written anyway. Follow a scripted `set` with
  `wcl check`.

A path that names nothing exits 3 and changes no file.

## `wcl fmt`

```console
$ wcl fmt <file> [--in-place] [--indent N] [--no-trailing-comma]
```

| Argument | Default | Meaning |
| --- | --- | --- |
| `<file>` | — | Path to a WCL source file, or `-` to read stdin and write stdout. |
| `--in-place` | off | Overwrite the file, atomically. Without it the formatted source goes to stdout. |
| `--indent N` | 2 | Spaces per indentation level. |
| `--no-trailing-comma` | off | Drop the trailing comma after every `match` arm. The parser accepts either form. |

Indentation, brace style, number radix, string-delimiter choice and spacing are normalized.
Comments survive, blank-line groupings survive up to one blank line, and item order is never
touched. Each comment keeps the marker it was written with, `//` or `#`.

A file with any syntax error is not formatted: `fmt` prints every syntax error on stderr,
nothing on stdout, leaves an `--in-place` file untouched, and exits 1.

```console
$ cat ugly.wcl
owner="x"
@document
type C { owner: utf8 }

$ wcl fmt ugly.wcl
owner = "x"
@document
type C {
  owner: utf8
}
```

### Checking format in CI

There is no `--check` flag. Compare the output against the file:

```console
$ wcl fmt config.wcl | diff -u config.wcl - && echo "formatted"
formatted
```

Unix `diff` (not `wcl diff`) exits 1 on any difference, so the `&&` chain fails the job and
the unified diff shows what `--in-place` would have done. Across a tree:

```console
$ find . -name '*.wcl' -exec sh -c 'for f; do wcl fmt "$f" | diff -u "$f" - || exit 1; done' _ {} + && echo "all formatted"
all formatted
```

Use `{} +`, not `{} \;`: `find` ignores the exit status of a `\;` command, so that form reports
success over an unformatted tree. With `+`, the `exit 1` makes `find` itself exit non-zero.

Run `wcl check` in the same job. `fmt` parses; it does not evaluate and does not run the
schema, so a gate that runs only `fmt` proves nothing about the data.

## `wcl diff`

```console
$ wcl diff <old> <new> [--exit-code]
```

| Argument | Meaning |
| --- | --- |
| `<old>` | The base document — a path, or a `<rev>:<path>` git specifier. |
| `<new>` | The new document — a path, or a `<rev>:<path>` git specifier. |
| `--exit-code` | Exit **5** when the documents differ, 0 when not, **3** when none was found but a value failed to evaluate. Without it, a diff that ran exits 0 either way. |

`--exit-code` is `git diff --exit-code` with a different number: 1 is already "a side did not
parse", so "differs" is 5. Errors keep their own codes (1, 3, 4, 64) under the flag.

```console
$ wcl diff --exit-code inventory.wcl inv2.wcl >/dev/null; echo $?
5
$ wcl diff --exit-code inventory.wcl inventory.wcl >/dev/null; echo $?
0
```

Not `diff(1)`. It compares the **evaluated** documents with imports resolved, so it reports
changes in the data rather than in the text. Each top-level block is an entity keyed
`kind:label`; nested field edits are reported by path, recursing into lists by index.

```console
$ wcl diff inventory.wcl inv2.wcl
# wcl diff inventory.wcl -> inv2.wcl — generated

modified "service:web" {
  field "port" {
    kind = :changed
    old = 8080u32
    new = 9090u32
  }
}
```

The output is itself WCL — a change set is a document, and `wcl parse` reads it back. There is
no second output format: a consumer that wants the diff structurally parses WCL, which it
already must do to have had two documents to compare. A change set carries no schema of its
own, so `wcl check` on one reports `modified` as an undeclared block kind; supply a schema for
`modified` / `removed` / `added` / `field` if you want it validated.

A formatting-only edit produces **no diff at all**. Neither does a comment edit, a reordering,
or a rewrite that moves a field into an import.

A block or top-level field that fails to evaluate on either side is dropped from the
comparison with a stderr line — `warning: entity '<key>' could not be evaluated, skipping` or
`warning: field '<name>' could not be evaluated, skipping` — and does not change the exit code.
A top-level field fails whenever the document declares no `@document` schema, so diff files
that have one.

### Reading a revision out of git

Either side may be `<rev>:<path>`. `wcl` materializes that revision into a temp tree, so the
old document's **imports resolve from that same revision**, not from your working copy.

```console
$ wcl diff HEAD~1:config.wcl config.wcl
$ wcl diff main:a.wcl feature:a.wcl
$ wcl diff v1.2.0:schema/main.wcl schema/main.wcl
```

### Upgrading a document

That form makes `wcl diff` an upgrade tool. When an imported library gains fields, changes a
default or renames a kind, ask what your *data* became:

```console
$ wcl diff v0.4.0:main.wcl main.wcl
```

Both sides evaluate against their own imports. The answer therefore folds in a new default that
now fills a field you never wrote, a computed value that moved because a builtin changed, and a
block that gathers somewhere else now. An empty diff after a library bump is a real result.

The working order is three commands: bump the import; run `wcl check` and fix what no longer
validates; run `wcl diff <old-rev>:main.wcl main.wcl` to see what moved silently. The upgrade is
done when all three have run, not when `wcl check` passes.

## `wcl init`

```console
$ wcl init <template> [dest] [-D key=value]... [--defaults] [--force]
$ wcl init [--list]
```

| Argument | Meaning |
| --- | --- |
| `<template>` | A built-in name, a user template name, or a path to a template `.wcl` file (or a folder holding `template.wcl`). Optional with `--list`. |
| `[dest]` | Destination directory. Defaults to the answered `name` property, then the template name. |
| `-D key=value` | Answer one property inline. Repeatable. Highest precedence. An undeclared key exits 64. |
| `--defaults` | Never prompt: use each property's default, and fail on one that has none. |
| `--force` | Write into the destination even if it exists and is not empty. |
| `--list` | List the templates and exit. |

No `<template>` (without `--list`) or a `-D` lacking `=` exits 64.

```console
$ wcl init --list
Built-in templates:
  minimal
  page
  book
  blog
  website
  presentation

User templates (/home/you/.local/share/wcl/templates):
  (none — add one as <that dir>/<name>/template.wcl)

Usage: wcl init <template> [dest]   (<template> may also be a path to a .wcl file or a folder containing template.wcl)
$ wcl init book ./handbook -D name=handbook --defaults
Created ./handbook from template 'book'
  main.wcl
  schema/main.wcl
  data/main.wcl
  wdoc/main.wcl
```

**Where an answer comes from**, first match wins: `-D key=value`; then the interactive prompt
(skipped under `--defaults`); then the property's `default` (and a property with no default,
under `--defaults`, is an error). For non-interactive use, repeat `-D` once per property.

**Template resolution** has its own order: built-in name, then user template, then disk path.
A built-in name shadows a user template of the same name.

A template is a WCL document declaring `property` blocks for the questions and `file` /
`folder` blocks for what to generate. Two rules catch every template author. First, a generated
file's content must use the **interpolating** heredoc `$<<TAG` — a plain `<<TAG` is literal, so
`${answer("name")}` lands verbatim. Second, a `property` instance sets its fields with `=`
(`prompt = "Project name"`), because it is a block instance and not a `type` declaration.

## `wcl repl`

```console
$ wcl repl [file]
```

With no argument it evaluates self-contained expressions. With a file, identifiers also
resolve against that document's top-level fields.

```console
$ wcl repl inventory.wcl
wcl> owner
"platform"
wcl> len(services)
2
wcl> :quit
```

`:quit` / `:q` or EOF (Ctrl-D) exits. No history, no line editing — it reads lines, which is
what makes it scriptable. A multi-line expression continues while brackets are unbalanced,
and the prompt becomes `... `.

The exit code depends on whether a human was watching. An **interactive** session always exits
0. A **piped** session reports the worst thing that happened — 3 if any evaluation failed,
else 1 if any parse failed.

```console
$ printf '1 +* 2\n' | wcl repl
parse error: wcl::parse

  × expected value, found '*'
   ╭─[<repl>:1:4]
 1 │ 1 +* 2
   ·    ┬
   ·    ╰── expected value
   ╰────
$ echo $?
1
```

## `wcl lsp`

```console
$ wcl lsp [--tcp host:port] [--log file]
```

| Argument | Meaning |
| --- | --- |
| `--tcp <addr>` | Listen on `host:port` instead of stdio. Each connection is an independent LSP session. |
| `--log <file>` | Write `tracing` log lines to this file. |

The default transport is **stdio**, which is what an editor expects — you configure your
editor to spawn this, you do not type it. `--log` takes a file and only a file: the server
never logs to stderr, because that would corrupt the stdio LSP stream.

The server provides diagnostics, formatting, document symbols, workspace symbol search,
go-to-definition and find-references across files, hover, completion, signature help, semantic
tokens and schema-violation code actions. An open buffer shadows the copy on disk.
Diagnostics are published to the file they were raised in: an error inside an imported file
lands on that file, open or not. Positions are UTF-8 when the client offers
`general.positionEncodings: ["utf-8"]`, otherwise UTF-16.

## `wcl wdoc build`

```console
$ wcl wdoc build <file> --out <dir> [--type html|markdown|pdf] [--site NAME] [--page-size a4|letter]
```

| Argument | Default | Meaning |
| --- | --- | --- |
| `<file>` | — | The entry document. |
| `--out <dir>` | — | Output directory. Created if missing. **Required.** |
| `--type` | `html` | Which renderer to run: `html`, `markdown` (alias `md`) or `pdf`. |
| `--site <name>` | every site | Build only this site, flat at `<out>`. See below — the "omitted" behaviour depends on `--type`. |
| `--page-size` | `a4` | `a4` or `letter`. **`--type pdf` only** — passing it with any other type exits 64. |

One command, three renderers over the same evaluated document.

```console
$ wcl wdoc build main.wcl --out _site
wrote 2 pages
$ wcl wdoc build main.wcl --out _md --type markdown
wrote 2 pages
$ wcl wdoc build main.wcl --out _pdf --type pdf
wrote 1 pdf
```

Two things differ per type rather than being unified, because the renderers genuinely differ.

**What the count means.** `html` and `markdown` count **pages**; `pdf` counts **sites**, since
it writes one file per site. The same document can legitimately report `wrote 3 pages` and
`wrote 2 pdfs`.

**What `--site` does when omitted.** For `html` and `markdown`, every site renders into its own
`<out>/<name>/` subdirectory (html also writes a chooser index at the root). For `pdf`, the
output is named after the **site**, and with no `site` block the source file's stem names the
PDF. A single-site document is unaffected either way.

Per type, briefly:

- **`html`** — one `.html` per page plus shared assets. The default, and what `serve` serves.
- **`markdown`** — one `.md` per page, plus the standalone `.svg` files the Markdown references
  for diagrams, terminals and wireframes. Aimed at AI / text consumers: zoomable diagrams
  render as plain SVG, equations stay LaTeX, videos are skipped.
- **`pdf`** — one paginated `.pdf` per site, rendered in pure Rust with no browser or external
  tool.

```console
$ wcl wdoc build main.wcl --out _md --type markdown
$ find _md -type f
_md/index.md
_md/one.md
_md/_wdoc/one-diagram-1.svg
```

## `wcl wdoc serve`

```console
$ wcl wdoc serve <file> [--addr ADDR] [--out DIR] [--site NAME] [--manual]
```

| Argument | Default | Meaning |
| --- | --- | --- |
| `<file>` | — | The entry document. |
| `--addr` | `127.0.0.1:8080` | Bind address, or `auto` to take the first free port near 8080. |
| `--out` | a temp directory | Output directory. A temp directory is removed on shutdown. |
| `--manual` | off | Do not rebuild when a file changes; note the change and rebuild on request. |
| `--site` | every site | Serve only this site at `/`. Omitted, each site is served under `/<name>/` with a chooser at `/`. |

```console
$ wcl wdoc serve main.wcl --out _serve
rendered 2 pages
serving http://127.0.0.1:8080  (source: main.wcl, out: _serve)
watching for changes — a saved file rebuilds the site
```

A saved change to any file the site reads rebuilds it, and the browser reloads. Enter in the
console, or `POST /__wdoc_rebuild`, asks for a rebuild; with `--manual` nothing else does. See
[`../wdoc/wdoc_outputs.md`](../wdoc/wdoc_outputs.md).

## See also

- [`lang_documents.md`](lang_documents.md) — the tree `parse`, `get` and `set` walk.
- [`lang_evaluation.md`](lang_evaluation.md) — the evaluate-and-edit split, and the error model behind the exit codes.
- [`lang_builtins.md`](lang_builtins.md) — every function a `repl` expression or a `set` value can call.
- [`../wdoc/wdoc_outputs.md`](../wdoc/wdoc_outputs.md) — the three `wcl wdoc build` output types in depth.
