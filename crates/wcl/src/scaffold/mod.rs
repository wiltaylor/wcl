//! `wcl init` — scaffold a new project folder from a WCL template.
//!
//! A *template* is a WCL document that `import <scaffold.wcl>`s the
//! embedded scaffold schema (see [`stdlib`]) and declares:
//!   - `property` blocks — questions whose answers the user supplies,
//!   - `file` blocks — generated files and their contents,
//!   - `folder` blocks — directories to create.
//!
//! Generation runs in two passes over the evaluated document. Pass 1
//! reads the `property` declarations (lazy evaluation never forces the
//! file bodies). We then resolve an answer for each property — `-D
//! key=value` on the CLI, an interactive prompt, or the property's
//! `default`, in that precedence.
//! Pass 2 re-opens the document with an `answer("name")` builtin bound to
//! the collected answers, so a file's `content` (typically a heredoc with
//! `${answer("name")}`) renders with the user's input substituted, and
//! writes the resulting tree to disk.

mod stdlib;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use wcl_lang::{Block, Document, Environment, EvalError, ParseError, Value, disk_loader, from_fn};

use crate::out::{err, errln, outln};
use crate::{EXIT_EVAL, EXIT_IO, EXIT_OK, EXIT_PARSE, EXIT_SCHEMA, EXIT_USAGE};

/// Built-in templates shipped with `wcl`, embedded in the binary. The
/// first element of each pair is the name used on the command line
/// (`wcl init <name>`); the second is the template source.
const BUILTIN_TEMPLATES: &[(&str, &str)] = &[
    ("minimal", include_str!("templates/minimal.wcl")),
    ("page", include_str!("templates/page.wcl")),
    ("book", include_str!("templates/book.wcl")),
    ("blog", include_str!("templates/blog.wcl")),
    ("website", include_str!("templates/website.wcl")),
    ("presentation", include_str!("templates/presentation.wcl")),
];

/// Manifest filename for a folder-based template (a built-in name resolves
/// to embedded source; a user / path template is a folder holding this).
const MANIFEST: &str = "template.wcl";

/// Entry point for the `init` subcommand. Returns a CLI exit code.
pub(crate) fn run_init(
    template: Option<String>,
    dest: Option<PathBuf>,
    defines: Vec<String>,
    defaults: bool,
    force: bool,
    list: bool,
) -> u8 {
    if list {
        list_templates();
        return EXIT_OK;
    }
    let Some(template) = template else {
        errln!("error: specify a template name (or `wcl init --list` to see the built-ins)");
        return EXIT_USAGE;
    };
    match run(&template, dest, &defines, defaults, force) {
        Ok(()) => EXIT_OK,
        Err(e) => e.report(),
    }
}

/// Print the built-in templates, any user templates found under
/// [`templates_dir`], and a usage line — the body of `wcl init --list`.
fn list_templates() {
    outln!("Built-in templates:");
    for (name, _) in BUILTIN_TEMPLATES {
        outln!("  {name}");
    }
    if let Some(dir) = templates_dir() {
        let users = user_templates();
        outln!("\nUser templates ({}):", dir.display());
        if users.is_empty() {
            outln!("  (none — add one as <that dir>/<name>/{MANIFEST})");
        } else {
            for (name, _) in &users {
                outln!("  {name}");
            }
        }
    }
    outln!(
        "\nUsage: wcl init <template> [dest]   (<template> may also be a path to a .wcl file or a folder containing {MANIFEST})"
    );
}

/// The XDG data directory WCL searches for user templates:
/// `$XDG_DATA_HOME/wcl/templates`, falling back to
/// `$HOME/.local/share/wcl/templates`. `None` when neither var is set.
fn templates_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_DATA_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => {
            let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
            PathBuf::from(home).join(".local").join("share")
        }
    };
    Some(base.join("wcl").join("templates"))
}

/// User templates discovered under [`templates_dir`]: each is a
/// subdirectory holding a `template.wcl` manifest. Returns `(name,
/// manifest_path)` pairs sorted by name.
fn user_templates() -> Vec<(String, PathBuf)> {
    let Some(dir) = templates_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let manifest = path.join(MANIFEST);
        if manifest.is_file()
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
        {
            out.push((name.to_string(), manifest));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// A failure during scaffolding, tagged with the matching CLI exit code.
enum InitError {
    /// The command line was wrong (a `-D` without `=`, or one naming no
    /// property).
    Usage(String),
    /// The filesystem refused, or the template asked for something invalid.
    Io(String),
    /// The template does not parse.
    Parse(ParseError),
    /// A template value failed to evaluate.
    Eval(EvalError),
    /// The template violates the scaffold schema.
    Schema(Vec<EvalError>),
}

impl InitError {
    /// Print the failure on stderr and return its exit code.
    fn report(self) -> u8 {
        match self {
            InitError::Usage(msg) => {
                errln!("error: {msg}");
                EXIT_USAGE
            }
            InitError::Io(msg) => {
                errln!("error: {msg}");
                EXIT_IO
            }
            InitError::Parse(e) => {
                errln!("{:?}", miette::Report::new(e));
                EXIT_PARSE
            }
            InitError::Eval(e) => {
                errln!("{:?}", miette::Report::new(e));
                EXIT_EVAL
            }
            InitError::Schema(errs) => {
                let count = errs.len();
                for e in errs {
                    errln!("{:?}", miette::Report::new(e));
                }
                errln!(
                    "template has {count} schema violation{}",
                    if count == 1 { "" } else { "s" }
                );
                EXIT_SCHEMA
            }
        }
    }
}

/// A property (question) declared by the template.
struct Prop {
    /// The name `answer("…")` and `-D` use.
    name: String,
    /// The question to ask, when not the name.
    prompt: Option<String>,
    /// The answer when the user gives none.
    default: Option<String>,
}

/// The files and folders a template generates. Each file is its
/// destination-relative `path` plus the evaluated `content`.
struct Tree {
    /// Each file's destination-relative path and its content.
    files: Vec<(String, String)>,
    /// Destination-relative directories to create.
    folders: Vec<String>,
}

/// The resolved source of a template: its text plus the base directory
/// imports resolve against (`None` for an embedded built-in) and an
/// identifier used to name the destination when none is given.
struct TemplateSrc {
    /// The template's text.
    source: String,
    /// The directory its imports resolve against.
    base_dir: Option<PathBuf>,
    /// Names the destination when the command line does not.
    ident: String,
}

/// Scaffold `template` into `dest`. The body of `wcl init`, minus the
/// `--list` shortcut and the exit-code mapping that [`run_init`] handles.
fn run(
    template: &str,
    dest: Option<PathBuf>,
    defines: &[String],
    defaults: bool,
    force: bool,
) -> Result<(), InitError> {
    let tpl = resolve_template(template)?;

    // Pass 1 — open with an empty answer map and read the property blocks.
    let discover = open_template(&tpl, empty_env())?;
    let props = read_properties(&discover)?;

    // Resolve answers (CLI > prompt/default).
    let cli = parse_defines(defines)?;
    if let Some(unknown) = cli.keys().find(|k| !props.iter().any(|p| p.name == **k)) {
        let known: Vec<&str> = props.iter().map(|p| p.name.as_str()).collect();
        return Err(InitError::Usage(format!(
            "`-D {unknown}`: the template declares no such property (it declares: {})",
            if known.is_empty() {
                "none".to_string()
            } else {
                known.join(", ")
            }
        )));
    }
    let interactive = !defaults && crate::atty_stdin();
    let mut answers = BTreeMap::new();
    for p in &props {
        let value = if let Some(v) = cli.get(&p.name) {
            v.clone()
        } else if interactive {
            prompt_user(p)?
        } else if let Some(d) = &p.default {
            d.clone()
        } else {
            return Err(InitError::Io(format!(
                "no answer for required property '{name}' (no default; supply `-D {name}=…` \
                 or run interactively)",
                name = p.name
            )));
        };
        answers.insert(p.name.clone(), value);
    }
    let answers = Arc::new(answers);

    // Pass 2 — re-open with the answers bound, validate, read the tree.
    let doc = open_template(&tpl, answer_env(answers.clone()))?;
    let errs = doc.schema_errors();
    if !errs.is_empty() {
        return Err(InitError::Schema(errs));
    }
    let tree = read_tree(&doc)?;

    // Choose and prepare the destination directory.
    let dest = dest.unwrap_or_else(|| {
        answers
            .get("name")
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&tpl.ident))
    });
    prepare_dest(&dest, force)?;

    // Write folders first (so empty ones survive), then files.
    let mut created: Vec<String> = Vec::new();
    for dir in &tree.folders {
        let path = safe_join(&dest, dir)?;
        std::fs::create_dir_all(&path)
            .map_err(|e| InitError::Io(format!("create dir {}: {e}", path.display())))?;
        created.push(format!("{dir}/"));
    }
    for (rel, content) in &tree.files {
        let path = safe_join(&dest, rel)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| InitError::Io(format!("create dir {}: {e}", parent.display())))?;
        }
        std::fs::write(&path, content)
            .map_err(|e| InitError::Io(format!("write {}: {e}", path.display())))?;
        created.push(rel.clone());
    }

    outln!("Created {} from template '{}'", dest.display(), tpl.ident);
    for c in &created {
        outln!("  {c}");
    }
    Ok(())
}

/// Resolve a template argument, in order of precedence: a built-in name
/// (embedded), a user template folder under the XDG data dir, then a path
/// on disk (a `.wcl` file or a folder holding a `template.wcl` manifest).
fn resolve_template(template: &str) -> Result<TemplateSrc, InitError> {
    // 1. A built-in name, embedded in the binary.
    if let Some((name, source)) = BUILTIN_TEMPLATES.iter().find(|(n, _)| *n == template) {
        return Ok(TemplateSrc {
            source: (*source).to_string(),
            base_dir: None,
            ident: (*name).to_string(),
        });
    }
    // 2. A user template: $XDG_DATA_HOME/wcl/templates/<name>/template.wcl.
    if let Some((name, manifest)) = user_templates().into_iter().find(|(n, _)| n == template) {
        return template_from_file(&manifest, name);
    }
    // 3. A path on disk: a `.wcl` file, or a folder holding template.wcl.
    let path = Path::new(template);
    if path.is_file() {
        let ident = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
            .to_string();
        return template_from_file(path, ident);
    }
    let dir_manifest = path.join(MANIFEST);
    if dir_manifest.is_file() {
        let ident = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
            .to_string();
        return template_from_file(&dir_manifest, ident);
    }

    let mut names: Vec<String> = BUILTIN_TEMPLATES
        .iter()
        .map(|(n, _)| n.to_string())
        .collect();
    names.extend(user_templates().into_iter().map(|(n, _)| n));
    Err(InitError::Io(format!(
        "unknown template '{template}': not a built-in or user template ({}), \
         and not a readable .wcl file or template folder",
        names.join(", ")
    )))
}

/// Build a [`TemplateSrc`] from a manifest `.wcl` file. Imports inside it
/// resolve relative to its directory; `ident` names the destination when
/// none is given on the command line.
fn template_from_file(manifest: &Path, ident: String) -> Result<TemplateSrc, InitError> {
    let source = std::fs::read_to_string(manifest)
        .map_err(|e| InitError::Io(format!("read template {}: {e}", manifest.display())))?;
    Ok(TemplateSrc {
        source,
        base_dir: manifest.parent().map(Path::to_path_buf),
        ident,
    })
}

/// An `Environment` whose `answer("name")` builtin always returns `none`
/// — used in pass 1, where only property declarations are read.
fn empty_env() -> Environment {
    answer_env(Arc::new(BTreeMap::new()))
}

/// An `Environment` exposing `answer(name) -> utf8`, resolving against the
/// collected answers (`none` for an unknown key).
fn answer_env(answers: Arc<BTreeMap<String, String>>) -> Environment {
    let mut env = Environment::new();
    env.add_builtin(
        "answer",
        from_fn(move |name: String| -> Value {
            match answers.get(&name) {
                Some(v) => Value::Utf8(v.clone()),
                None => Value::None,
            }
        }),
    );
    env
}

/// Open `tpl` under `env` with the scaffold schema importable.
fn open_template(tpl: &TemplateSrc, env: Environment) -> Result<Document, InitError> {
    let loader = stdlib::schema_registry().loader(disk_loader());
    Document::open_at_with_loader(
        &tpl.source,
        "<template>",
        tpl.base_dir.clone(),
        &env,
        loader,
    )
    .map_err(InitError::Parse)
}

/// The template's `property` blocks, in source order.
fn read_properties(doc: &Document) -> Result<Vec<Prop>, InitError> {
    let mut props = Vec::new();
    for b in doc.blocks() {
        if b.kind() != "property" {
            continue;
        }
        let name = block_label(&b)?.ok_or_else(|| {
            InitError::Io("a `property` block is missing its name label".to_string())
        })?;
        props.push(Prop {
            name,
            prompt: field_string(&b, "prompt")?,
            default: field_string(&b, "default")?,
        });
    }
    Ok(props)
}

/// Read the `file` and `folder` blocks. Returns `(files, folders)` where
/// each file is `(path, content)`. A block whose `when` field evaluates to
/// `false` is skipped (conditional generation, gated on answers).
fn read_tree(doc: &Document) -> Result<Tree, InitError> {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for b in doc.blocks() {
        match b.kind() {
            "file" => {
                if field_bool(&b, "when")? == Some(false) {
                    continue;
                }
                let path = block_label(&b)?.ok_or_else(|| {
                    InitError::Io("a `file` block is missing its path label".to_string())
                })?;
                let content = field_string(&b, "content")?.unwrap_or_default();
                files.push((path, content));
            }
            "folder" => {
                if field_bool(&b, "when")? == Some(false) {
                    continue;
                }
                let path = block_label(&b)?.ok_or_else(|| {
                    InitError::Io("a `folder` block is missing its path label".to_string())
                })?;
                folders.push(path);
            }
            _ => {}
        }
    }
    Ok(Tree { files, folders })
}

/// First inline label of `block` as a string, evaluating it.
fn block_label(block: &Block) -> Result<Option<String>, InitError> {
    let labels = block.labels().map_err(InitError::Eval)?;
    Ok(labels.first().and_then(value_string))
}

/// Value of a named field as a string, evaluating it. `None` when the
/// field is absent.
fn field_string(block: &Block, name: &str) -> Result<Option<String>, InitError> {
    match block.field(name) {
        Some(f) => match f.value() {
            Ok(v) => Ok(value_string(v)),
            Err(e) => Err(InitError::Eval(e.clone())),
        },
        None => Ok(None),
    }
}

/// A block's boolean field, evaluated. `None` when absent or not a bool.
fn field_bool(block: &Block, name: &str) -> Result<Option<bool>, InitError> {
    match block.field(name) {
        Some(f) => match f.value() {
            Ok(Value::Bool(b)) => Ok(Some(*b)),
            Ok(_) => Ok(None),
            Err(e) => Err(InitError::Eval(e.clone())),
        },
        None => Ok(None),
    }
}

/// Coerce a scalar `Value` to a string. Strings pass through; `none`
/// yields `None`; other scalars use their display form.
fn value_string(v: &Value) -> Option<String> {
    match v {
        Value::Utf8(s) | Value::Ascii(s) => Some(s.clone()),
        Value::None => None,
        other => Some(other.to_string()),
    }
}

/// Parse each `-D key=value`. The last value for a key wins.
fn parse_defines(defines: &[String]) -> Result<BTreeMap<String, String>, InitError> {
    let mut map = BTreeMap::new();
    for d in defines {
        let (k, v) = d
            .split_once('=')
            .ok_or_else(|| InitError::Usage(format!("invalid `-D {d}`: expected key=value")))?;
        map.insert(k.to_string(), v.to_string());
    }
    Ok(map)
}

/// Ask the user for one property's answer: the label (its `prompt`, else
/// its name) and any `default` are written to stderr — keeping stdout clean
/// — and the reply is read from stdin. An empty reply takes the default.
fn prompt_user(p: &Prop) -> Result<String, InitError> {
    let label = p.prompt.clone().unwrap_or_else(|| p.name.clone());
    match &p.default {
        Some(d) => err!("{label} [{d}]: "),
        None => err!("{label}: "),
    }
    crate::out::flush_stderr();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| InitError::Io(format!("failed to read answer: {e}")))?;
    let trimmed = line.trim_end_matches(['\n', '\r']);
    if trimmed.is_empty() {
        Ok(p.default.clone().unwrap_or_default())
    } else {
        Ok(trimmed.to_string())
    }
}

/// Ensure `dest` is safe to write into: created if missing, and either
/// empty or `--force`d.
fn prepare_dest(dest: &Path, force: bool) -> Result<(), InitError> {
    if dest.exists() {
        if !dest.is_dir() {
            return Err(InitError::Io(format!(
                "destination '{}' exists and is not a directory",
                dest.display()
            )));
        }
        let non_empty = std::fs::read_dir(dest)
            .map(|mut it| it.next().is_some())
            .unwrap_or(false);
        if non_empty && !force {
            return Err(InitError::Io(format!(
                "destination '{}' is not empty (use --force to write into it)",
                dest.display()
            )));
        }
    }
    std::fs::create_dir_all(dest)
        .map_err(|e| InitError::Io(format!("create dir {}: {e}", dest.display())))?;
    Ok(())
}

/// Join a template-supplied relative path onto `dest`, rejecting absolute
/// paths and any `..` component so a template can't escape the
/// destination directory.
fn safe_join(dest: &Path, rel: &str) -> Result<PathBuf, InitError> {
    let rp = Path::new(rel);
    for comp in rp.components() {
        match comp {
            Component::ParentDir => {
                return Err(InitError::Io(format!(
                    "template path '{rel}' must not escape the destination (contains `..`)"
                )));
            }
            Component::Prefix(_) | Component::RootDir => {
                return Err(InitError::Io(format!(
                    "template path '{rel}' must be relative"
                )));
            }
            _ => {}
        }
    }
    Ok(dest.join(rp))
}
