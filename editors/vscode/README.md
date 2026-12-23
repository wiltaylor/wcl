# wcl-vscode

A minimal VS Code extension that wires `wcl lsp` into VS Code as the language server for `.wcl` files.

## Build

```bash
cd editors/vscode
npm install
npm run compile
```

Then point VS Code at the folder via `code --extensionDevelopmentPath=$(pwd)` (or use the "Extension Development Host" launch config) and open any `.wcl` file.

## Configuration

- `wcl.serverPath` (default `"wcl"`) — path to the `wcl` binary on disk. When left
  at the default, the extension uses the `wcl` on `PATH`. When there is none (VS Code
  started from a desktop launcher often doesn't inherit your shell's `PATH`), it
  probes where the installers put the binary: `~/.local/bin`, `~/.cargo/bin`,
  `/usr/local/bin` and `/opt/homebrew/bin`, or on Windows
  `%LOCALAPPDATA%\Programs\wcl` and `%USERPROFILE%\.cargo\bin`. Set this to an
  absolute path if your binary lives elsewhere.
- `wcl.root` (default empty) — the root document, relative to the first workspace
  folder. The server checks an imported file as part of its root, so schemas the root
  supplies resolve. When empty, the server uses `main.wcl` in the workspace folder if
  there is one, and otherwise checks each file on its own.

Reload the window after you change either setting.

## Highlighting

Syntax highlighting comes from a bundled TextMate grammar at
`syntaxes/wcl.tmLanguage.json` and works the moment a `.wcl` file is opened,
without needing the language server to be reachable. Once the LSP connects, its
semantic tokens layer on top to refine identifier categories the TextMate grammar
can't disambiguate (e.g., distinguishing user-defined types from fields).

## Rename

Rename uses declaration identities and lexical scope, including unsaved imported
files. It supports block and decorator kind names, union variants, shorthand
pattern bindings, and typed symbol-set entries. Renaming a shorthand binding
expands it to preserve the field selector.

Kind renames also update matching literal names in schema metadata and reflection
calls. Comments, ordinary string text, and unrelated names are left unchanged.
The server rejects ambiguous targets, computed semantic names, and names without
an editable declaration. For documents that pass schema validation, it also checks
that the proposed edits preserve that validation before returning them.

## Status

This is a contributor-built stub — there is no marketplace listing. Most of the
language intelligence (diagnostics, completion, hover, semantic tokens, …) comes
from the server in `crates/wcl_lsp`; the extension itself wires up the language
client and ships the TextMate grammar for static highlighting.
