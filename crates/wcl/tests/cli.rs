//! The `wcl` binary's subcommands, driven end to end: output and exit codes.

use std::path::PathBuf;

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
}

fn wcl() -> Command {
    Command::cargo_bin("wcl").expect("wcl binary built")
}

#[test]
fn check_ok_on_basic_example() {
    wcl()
        .arg("check")
        .arg(examples_dir().join("basic.wcl"))
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn parse_prints_document_tree() {
    wcl()
        .arg("parse")
        .arg(examples_dir().join("basic.wcl"))
        .assert()
        .success()
        .stderr(predicate::str::is_empty())
        .stdout(predicate::str::contains("service \"web\" {"))
        .stdout(predicate::str::contains("name = \"alpha\""))
        .stdout(predicate::str::contains("port = 8080"));
}

/// A value that fails to evaluate keeps its placeholder in the tree, but
/// its diagnostic goes to stderr and the command fails with 3.
#[test]
fn parse_reports_eval_errors_on_stderr_and_exits_3() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("bad.wcl");
    std::fs::write(
        &file,
        "@document type D { a: i64  b: i64 }\na = 1\nb = 1 / 0\n",
    )
    .unwrap();
    wcl()
        .arg("parse")
        .arg(&file)
        .assert()
        .code(3)
        .stdout(predicate::str::contains("a = 1"))
        .stdout(predicate::str::contains("b = <error: "))
        .stderr(predicate::str::contains("cannot divide by zero"))
        .stderr(predicate::str::contains("1 evaluation error"));
}

#[test]
fn a_value_that_nests_too_deep_is_an_error_not_a_crash() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("deep.wcl");
    std::fs::write(
        &path,
        "@schemaless x = fold(range(0, 30000), 0, fn(v: any, i: i64) -> any [v])\n",
    )
    .expect("write");
    wcl()
        .arg("get")
        .arg(&path)
        .arg("x")
        .assert()
        .code(3)
        .stderr(predicate::str::contains(
            "value nesting limit exceeded (max 640 levels)",
        ));
}

#[test]
fn check_reports_syntax_error_and_exits_nonzero() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("bad.wcl");
    std::fs::write(&file, "name =\n").expect("write fixture");
    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("expected value"));
}

#[test]
fn check_reports_undeclared_decorator_with_its_source_span() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("decorators.wcl");
    std::fs::write(
        &file,
        "@document type Root { title: utf8 }\n@missing\ntitle = \"Hello\"\n",
    )
    .expect("write fixture");

    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "decorator 'missing' has no @decorator declaration",
        ))
        .stderr(predicate::str::contains("@missing"));
}

#[test]
fn check_renders_an_imported_decorator_error_against_the_imported_source() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    let imported = tmp.path().join("imported.wcl");
    std::fs::write(&main, "import \"./imported.wcl\"\n").expect("write main fixture");
    std::fs::write(
        &imported,
        "@document type Root { title: utf8 }\n@missing\ntitle = \"Imported\"\n",
    )
    .expect("write imported fixture");

    wcl()
        .arg("check")
        .arg(&main)
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "decorator 'missing' has no @decorator declaration",
        ))
        .stderr(predicate::str::contains("imported.wcl"))
        .stderr(predicate::str::contains("@missing"));
}

#[test]
fn check_refuses_a_redeclaration_that_conflicts_with_an_imported_parent() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("mcus.wcl");
    std::fs::write(tmp.path().join("parts.wcl"), "type Part { width: u32 }\n")
        .expect("write parent fixture");
    std::fs::write(
        &main,
        "import \"./parts.wcl\"\n@block(\"mcu\") type Mcu extends Part { width: u16? }\n",
    )
    .expect("write child fixture");

    // Same exit code as the same-file case: the document never opens.
    wcl()
        .arg("check")
        .arg(&main)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "conflicting type for field 'width' in 'Mcu' (across extends)",
        ))
        .stderr(predicate::str::contains("parts.wcl"))
        .stderr(predicate::str::contains("mcus.wcl:2"))
        .stderr(predicate::str::contains("width: u16?"));
}

#[test]
fn check_refuses_an_unknown_type_in_an_imported_file() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    std::fs::write(tmp.path().join("lib.wcl"), "type T { x: bogus }\n").expect("write lib fixture");
    std::fs::write(&main, "import \"lib.wcl\"\n").expect("write main fixture");

    // Exit 1, as for the same mistake in the root: the document never
    // opens. The caret is in the file that wrote the name.
    wcl()
        .arg("check")
        .arg(&main)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("unknown type 'bogus'"))
        .stderr(predicate::str::contains("lib.wcl:1:13]"))
        .stderr(predicate::str::contains("main.wcl").not());
}

#[test]
fn check_eval_refuses_an_unknown_type_in_an_in_block_import() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    std::fs::write(tmp.path().join("frag.wcl"), "type T { x: bogus }\n")
        .expect("write frag fixture");
    std::fs::write(
        &main,
        "@schemaless\nsvc \"a\" {\n  import \"frag.wcl\"\n}\n@schemaless\nsvc \"b\" {\n  import \"frag.wcl\"\n}\n",
    )
    .expect("write main fixture");

    // The plain walk skips `@schemaless` bodies, so it never loads the
    // import and has nothing to report.
    wcl().arg("check").arg(&main).assert().success();
    // Forcing the blocks loads it. Exit 1, as for the same file imported
    // at the top level: the import did not open. Two blocks splice the
    // file in, and it is one problem.
    wcl()
        .arg("check")
        .arg("--eval")
        .arg(&main)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "failed to import 'frag.wcl': unknown type 'bogus'",
        ))
        .stderr(predicate::str::contains("frag.wcl:1:13]"))
        .stderr(predicate::str::contains("main.wcl: 1 import error"));
}

#[test]
fn parse_and_get_report_a_failed_in_block_import() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    std::fs::write(
        tmp.path().join("frag.wcl"),
        "type T { x: bogus }\nport = 80\n",
    )
    .expect("write frag fixture");
    std::fs::write(&main, "@schemaless\nsvc {\n  import \"frag.wcl\"\n}\n")
        .expect("write main fixture");

    // The tree shows where the import's items would have been.
    wcl()
        .arg("parse")
        .arg(&main)
        .assert()
        .code(3)
        .stdout(predicate::str::contains(
            "import <error: failed to import 'frag.wcl': unknown type 'bogus'>",
        ))
        .stderr(predicate::str::contains("main.wcl: 1 evaluation error"));
    // A path into the file that failed says why it names nothing.
    wcl()
        .arg("get")
        .arg(&main)
        .arg("svc.port")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("unknown type 'bogus'"))
        .stderr(predicate::str::contains("no such path").not());
}

#[test]
fn check_reports_a_bad_in_block_import_the_schema_walk_loads() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    std::fs::write(tmp.path().join("frag.wcl"), "type T extends Nowhere {}\n")
        .expect("write frag fixture");
    std::fs::write(
        &main,
        "@document type Root { @child(\"svc\") svc: Svc }\n\
         @block(\"svc\") type Svc { port: u16? }\n\
         svc {\n  import \"frag.wcl\"\n}\n",
    )
    .expect("write main fixture");

    for args in [&["check"][..], &["check", "--eval"][..]] {
        wcl()
            .args(args)
            .arg(&main)
            .assert()
            .code(1)
            .stderr(predicate::str::contains(
                "unknown extends target 'Nowhere' in 'T'",
            ))
            .stderr(predicate::str::contains("main.wcl: 1 import error"));
    }
}

#[test]
fn check_renders_an_imported_global_validation_against_its_source() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    let first = tmp.path().join("first.wcl");
    let second = tmp.path().join("second.wcl");
    std::fs::write(
        &main,
        "@document type Root { @children(\"item\") items: list<Item> }\n\
         @block(\"item\") type Item { @inline(0) id: identifier }\n\
         import \"./first.wcl\"\n\
         import \"./second.wcl\"\n",
    )
    .expect("write main fixture");
    std::fs::write(&first, "item duplicate {}\n").expect("write first fixture");
    std::fs::write(&second, "item duplicate {}\n").expect("write second fixture");

    wcl()
        .arg("check")
        .arg(&main)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("duplicate id"))
        .stderr(predicate::str::contains("second.wcl"))
        .stderr(predicate::str::contains("item duplicate"));
}

#[test]
fn check_renders_a_lazy_imported_decorator_error_against_its_source() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    let fragment = tmp.path().join("fragment.wcl");
    std::fs::write(
        &main,
        "@document type Root { @children(\"item\") items: list<Item> }\n\
         @block(\"item\") type Item { title: utf8 }\n\
         item { import \"./fragment.wcl\" }\n",
    )
    .expect("write main fixture");
    std::fs::write(&fragment, "@missing\ntitle = \"Imported\"\n").expect("write fragment fixture");

    wcl()
        .arg("check")
        .arg(&main)
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "decorator 'missing' has no @decorator declaration",
        ))
        .stderr(predicate::str::contains("fragment.wcl"))
        .stderr(predicate::str::contains("@missing"));
}

#[test]
fn check_renders_an_in_block_imported_error_against_its_fragment() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    let fragment = tmp.path().join("fragment.wcl");
    std::fs::write(
        &main,
        "@document type Root { @children(\"item\") items: list<Item> }\n\
         @block(\"item\") type Item { title: utf8 }\n\
         item { import \"./fragment.wcl\" }\n",
    )
    .expect("write main fixture");
    std::fs::write(&fragment, "rogue = true\n").expect("write fragment fixture");

    wcl()
        .arg("check")
        .arg(&main)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("field 'rogue' is not declared"))
        .stderr(predicate::str::contains("fragment.wcl:1:1]"))
        .stderr(predicate::str::contains("@document type Root").not());
}

/// A file that cannot be read is an I/O failure (4), not a parse failure
/// (1), and every command that opens a document agrees.
#[test]
fn check_reports_missing_file() {
    wcl()
        .arg("check")
        .arg("does-not-exist.wcl")
        .assert()
        .code(4);
}

#[test]
fn every_command_maps_a_missing_file_to_exit_4() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let missing = tmp.path().join("does-not-exist.wcl");
    let present = tmp.path().join("present.wcl");
    std::fs::write(&present, "x = 1\n").unwrap();
    let cases: Vec<Vec<std::ffi::OsString>> = vec![
        vec!["check".into(), missing.clone().into()],
        vec!["parse".into(), missing.clone().into()],
        vec!["eval".into(), missing.clone().into(), "x".into()],
        vec!["set".into(), missing.clone().into(), "x".into(), "2".into()],
        vec!["fmt".into(), missing.clone().into()],
        vec!["repl".into(), missing.clone().into()],
        vec![
            "diff".into(),
            missing.clone().into(),
            present.clone().into(),
        ],
        vec![
            "diff".into(),
            present.clone().into(),
            missing.clone().into(),
        ],
    ];
    for args in cases {
        wcl()
            .args(&args)
            .write_stdin("")
            .assert()
            .code(4)
            .stderr(predicate::str::is_empty().not());
    }
    // `--json` reports the same failure on stdout, with the same code.
    wcl()
        .args(["check", "--json"])
        .arg(&missing)
        .assert()
        .code(4)
        .stdout(predicate::str::contains("\"ok\": false"));
}

#[test]
fn fmt_reports_missing_file_as_io_error() {
    wcl()
        .arg("fmt")
        .arg("does-not-exist.wcl")
        .assert()
        .code(4)
        .stderr(predicate::str::contains("does-not-exist.wcl"));
}

// ---------------------------------------------------------------------------
// Usage errors: exit 64 (`EX_USAGE`), except `--help` / `--version`, which
// print to stdout and succeed.
// ---------------------------------------------------------------------------

#[test]
fn unknown_flag_is_a_usage_error() {
    wcl()
        .args(["check", "--no-such-flag", "x.wcl"])
        .assert()
        .code(64)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("--no-such-flag"));
}

#[test]
fn missing_argument_and_missing_subcommand_are_usage_errors() {
    wcl().arg("check").assert().code(64);
    wcl().assert().code(64);
    wcl().arg("no-such-command").assert().code(64);
}

#[test]
fn help_and_version_exit_zero_on_stdout() {
    for args in [
        vec!["--help"],
        vec!["-h"],
        vec!["check", "--help"],
        vec!["help"],
    ] {
        wcl()
            .args(&args)
            .assert()
            .code(0)
            .stdout(predicate::str::contains("Usage"))
            .stderr(predicate::str::is_empty());
    }
    wcl()
        .arg("--version")
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("wcl "));
}

#[test]
fn init_without_a_template_is_a_usage_error() {
    wcl()
        .arg("init")
        .assert()
        .code(64)
        .stderr(predicate::str::contains("--list"));
}

#[test]
fn init_malformed_define_is_a_usage_error() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    wcl()
        .args(["init", "minimal"])
        .arg(tmp.path().join("proj"))
        .args(["-D", "no-equals-sign", "--defaults"])
        .assert()
        .code(64)
        .stderr(predicate::str::contains("key=value"));
}

#[test]
fn eval_prints_top_level_field() {
    wcl()
        .arg("eval")
        .arg(examples_dir().join("basic.wcl"))
        .arg("name")
        .assert()
        .success()
        .stdout(predicate::str::contains("\"alpha\""));
}

#[test]
fn eval_walks_dotted_path_into_block() {
    wcl()
        .arg("eval")
        .arg(examples_dir().join("basic.wcl"))
        .arg("service.port")
        .assert()
        .success()
        .stdout(predicate::str::contains("8080"));
}

#[test]
fn eval_reports_unknown_path() {
    wcl()
        .arg("eval")
        .arg(examples_dir().join("basic.wcl"))
        .arg("nope")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("no such path"));
}

#[test]
fn eval_suggests_near_match_for_typo_path() {
    wcl()
        .arg("eval")
        .arg(examples_dir().join("basic.wcl"))
        .arg("nam")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("did you mean: name"));
}

#[test]
fn check_summarises_schema_violations() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("bad.wcl");
    std::fs::write(&file, "@document\ntype Doc { name: utf8 }\nstray = 1\n")
        .expect("write fixture");
    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("schema violation"));
}

#[test]
fn check_ok_on_connections_example() {
    wcl()
        .arg("check")
        .arg(examples_dir().join("connections.wcl"))
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn parse_prints_connection_decl_and_statements() {
    wcl()
        .arg("parse")
        .arg(examples_dir().join("connections.wcl"))
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "connection DependsOn: Service -> Service : EdgeKind",
        ))
        .stdout(predicate::str::contains("web -> db"))
        .stdout(predicate::str::contains("web -> cache :uses"));
}

#[test]
fn eval_renders_interpolated_field() {
    wcl()
        .arg("eval")
        .arg(examples_dir().join("interpolation.wcl"))
        .arg("greeting")
        .assert()
        .success()
        .stdout(predicate::str::contains("Hello, alice!"))
        .stdout(predicate::str::contains("4 item(s)"));
}

#[test]
fn eval_renders_heredoc_field_as_multiline() {
    wcl()
        .arg("eval")
        .arg(examples_dir().join("heredoc.wcl"))
        .arg("message")
        .assert()
        .success()
        .stdout(predicate::str::contains("Hello, world."))
        .stdout(predicate::str::contains("Goodbye, world."));
}

#[test]
fn eval_walks_into_decomposed_connections_field() {
    wcl()
        .arg("eval")
        .arg(examples_dir().join("connections.wcl"))
        .arg("deps")
        .assert()
        .success()
        .stdout(predicate::str::contains("DependsOn"))
        .stdout(predicate::str::contains("destination: \"db\""))
        .stdout(predicate::str::contains("destination: \"cache\""));
}

#[test]
fn eval_reflective_decorator_queries() {
    let file = examples_dir().join("reflect_decorators.wcl");
    // `decorator_names` on a type — positional decorator name first.
    wcl()
        .arg("eval")
        .arg(&file)
        .arg("book_decs")
        .assert()
        .success()
        .stdout(predicate::str::contains("\"block\""))
        .stdout(predicate::str::contains("\"schemaless\""));
    // `decorator_arg` reading a positional slot via schema dispatch.
    wcl()
        .arg("eval")
        .arg(&file)
        .arg("book_block_name")
        .assert()
        .success()
        .stdout(predicate::str::contains("\"book\""));
    // Member access walks Type -> TypeField; inline slot resolves.
    wcl()
        .arg("eval")
        .arg(&file)
        .arg("title_inline_idx")
        .assert()
        .success()
        .stdout(predicate::str::contains("0"));
    // Missing decorator -> none.
    wcl()
        .arg("eval")
        .arg(&file)
        .arg("missing_dec")
        .assert()
        .success()
        .stdout(predicate::str::contains("none"));
}

#[test]
fn fmt_to_stdout_is_idempotent_on_basic_example() {
    let first = wcl()
        .arg("fmt")
        .arg(examples_dir().join("basic.wcl"))
        .assert()
        .success();
    let formatted = String::from_utf8(first.get_output().stdout.clone()).unwrap();

    // Write the formatted output to a temp file and reformat it. The
    // second pass must produce byte-identical output (idempotence).
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("once.wcl");
    std::fs::write(&file, &formatted).expect("write fmt output");
    let second = wcl().arg("fmt").arg(&file).assert().success();
    let formatted2 = String::from_utf8(second.get_output().stdout.clone()).unwrap();
    assert_eq!(formatted, formatted2);
}

#[test]
fn fmt_in_place_rewrites_file_atomically() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("input.wcl");
    // Non-canonical input: extra whitespace + a trailing semicolon-
    // looking thing the printer will normalise.
    std::fs::write(&file, "@schemaless x  =   1\n").expect("write fixture");

    wcl()
        .arg("fmt")
        .arg("--in-place")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("formatted "));

    let after = std::fs::read_to_string(&file).expect("read after fmt");
    assert_eq!(after, "@schemaless x = 1\n");

    // A second run finds nothing to do and says so without rewriting.
    wcl()
        .arg("fmt")
        .arg("--in-place")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("unchanged"));
}

#[test]
fn fmt_reports_parse_error_via_exit_code() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("broken.wcl");
    std::fs::write(&file, "name =\n").expect("write fixture");
    wcl()
        .arg("fmt")
        .arg(&file)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("expected value"));
}

#[cfg(unix)]
#[test]
fn file_edits_preserve_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().expect("mkdir tempdir");
    for command in ["fmt", "set"] {
        let file = tmp.path().join(format!("{command}.wcl"));
        std::fs::write(&file, "@schemaless x  =   1\n").expect("write fixture");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640))
            .expect("set permissions");
        let mut cmd = wcl();
        cmd.arg(command).arg(&file);
        if command == "fmt" {
            cmd.arg("--in-place");
        } else {
            cmd.args(["x", "2"]);
        }
        cmd.assert().success();
        let permissions = std::fs::metadata(&file)
            .expect("file metadata")
            .permissions();
        assert_eq!(permissions.mode() & 0o777, 0o640, "{command}");
        let expected = if command == "fmt" { "1" } else { "2" };
        wcl()
            .arg("get")
            .arg(&file)
            .arg("x")
            .assert()
            .success()
            .stdout(format!("{expected}\n"));
    }
}

#[cfg(unix)]
#[test]
fn file_edits_follow_symlinks_without_replacing_them() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().expect("mkdir tempdir");
    for command in ["fmt", "set"] {
        let dir = tmp.path().join(command);
        std::fs::create_dir(&dir).expect("mkdir fixture");
        let target = dir.join("target.wcl");
        let link = dir.join("link.wcl");
        std::fs::write(&target, "@schemaless x  =   1\n").expect("write fixture");
        symlink("target.wcl", dir.join("middle.wcl")).expect("symlink target");
        symlink("middle.wcl", &link).expect("symlink middle");
        let mut cmd = wcl();
        cmd.arg(command).arg(&link);
        if command == "fmt" {
            cmd.arg("--in-place");
        } else {
            cmd.args(["x", "2"]);
        }
        cmd.assert().success();
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            std::path::Path::new("middle.wcl")
        );
        assert_eq!(
            std::fs::read_link(dir.join("middle.wcl")).unwrap(),
            std::path::Path::new("target.wcl")
        );
        let expected = if command == "fmt" { "1" } else { "2" };
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            format!("@schemaless x = {expected}\n")
        );
    }
}

#[test]
fn get_is_an_alias_of_eval() {
    let eval_out = wcl()
        .arg("eval")
        .arg(examples_dir().join("basic.wcl"))
        .arg("name")
        .assert()
        .success();
    let get_out = wcl()
        .arg("get")
        .arg(examples_dir().join("basic.wcl"))
        .arg("name")
        .assert()
        .success();
    assert_eq!(
        eval_out.get_output().stdout,
        get_out.get_output().stdout,
        "wcl get and wcl eval produce different output"
    );
}

#[test]
fn get_reads_a_field_of_a_root_field_holding_a_record() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("hosts.wcl");
    std::fs::write(
        &file,
        "type Host { name: utf8  port: u16 }\n\
         @document type D { host: Host  label: utf8 }\n\
         host = { name: \"web\", port: 80u16 }\n\
         label = host.name\n",
    )
    .expect("write fixture");

    for path in ["host.name", "label"] {
        wcl()
            .arg("get")
            .arg(&file)
            .arg(path)
            .assert()
            .success()
            .stdout("\"web\"\n");
    }
    wcl()
        .arg("check")
        .arg("--eval")
        .arg(&file)
        .assert()
        .success();
}

#[test]
fn check_eval_names_the_missing_field_of_a_record() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("hosts.wcl");
    std::fs::write(
        &file,
        "type Host { name: utf8 }\n\
         @document type D { host: Host  label: utf8 }\n\
         host = { name: \"web\" }\n\
         label = host.nope\n",
    )
    .expect("write fixture");

    wcl()
        .arg("check")
        .arg("--eval")
        .arg(&file)
        .assert()
        .code(3)
        // miette wraps the message, so match the parts either side of
        // the break.
        .stderr(predicate::str::contains("record of type 'Host'"))
        .stderr(predicate::str::contains("'nope'"))
        .stderr(predicate::str::contains("its fields are: name"));
}

#[test]
fn check_eval_names_the_declared_type_of_a_list_element() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("rows.wcl");
    std::fs::write(
        &file,
        "type Row { name: utf8 }\n\
         @document type D { rows: list<Row>  label: utf8 }\n\
         rows = [{ name: \"a\" }]\n\
         label = at(rows, 0).nope\n",
    )
    .expect("write fixture");

    wcl()
        .arg("check")
        .arg("--eval")
        .arg(&file)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("record of type 'Row'"))
        .stderr(predicate::str::contains("its fields are: name"));
}

#[test]
fn check_eval_names_the_declared_type_of_a_refused_argument() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("rows.wcl");
    std::fs::write(
        &file,
        "type Row { name: utf8 }\n\
         @document type D { rows: list<Row>  label: utf8 }\n\
         rows = [{ name: \"a\" }]\n\
         fn f(n: utf8) -> utf8 n\n\
         label = f(at(rows, 0))\n",
    )
    .expect("write fixture");

    wcl()
        .arg("check")
        .arg("--eval")
        .arg(&file)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("wcl::eval::argument_type"))
        .stderr(predicate::str::contains(
            "expects utf8, got record of type 'Row'",
        ));
}

#[test]
fn check_eval_names_the_declared_type_of_a_callback_argument_and_a_list_element() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("rows.wcl");
    std::fs::write(
        &file,
        "type Row { name: utf8 }\n\
         @document type D { rows: list<Row>  names: list<utf8>  label: utf8 }\n\
         rows = [{ name: \"a\" }]\n\
         fn f(ns: list<utf8>) -> utf8 \"x\"\n\
         names = map(rows, fn(n: utf8) -> utf8 n)\n\
         label = f(rows)\n",
    )
    .expect("write fixture");

    wcl()
        .arg("check")
        .arg("--eval")
        .arg(&file)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("wcl::eval::argument_type"))
        .stderr(predicate::str::contains(
            "of fn literal expects utf8, got record of type 'Row'",
        ))
        .stderr(predicate::str::contains("record of type 'Row'").count(2));
}

#[test]
fn get_follows_a_reference_to_a_block() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("services.wcl");
    std::fs::write(
        &file,
        "@block(\"service\") type Service {\n\
         \x20 @inline(0) id: identifier\n\
         \x20 host: utf8\n\
         \x20 upstream: &Service?\n\
         }\n\
         @document type D { @children(\"service\") services: list<Service>  h: utf8 }\n\
         service db  { host = \"db.local\" }\n\
         service api { host = \"api.local\"  upstream = services.db }\n\
         service web { host = \"web.local\"  upstream = services.api }\n\
         h = at([services.web], 0).upstream.host\n",
    )
    .expect("write fixture");

    for (path, out) in [
        ("services.web.upstream.host", "\"api.local\"\n"),
        ("services.web.upstream.upstream.host", "\"db.local\"\n"),
        ("services.web.upstream", "&services.api<block>\n"),
    ] {
        wcl()
            .arg("get")
            .arg(&file)
            .arg(path)
            .assert()
            .success()
            .stdout(out);
    }
    wcl()
        .arg("check")
        .arg("--eval")
        .arg(&file)
        .assert()
        .success();
}

#[test]
fn set_updates_top_level_field_in_named_file() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    std::fs::write(&file, "@schemaless brand = \"wcl\"\n").expect("write fixture");

    wcl()
        .arg("set")
        .arg(&file)
        .arg("brand")
        .arg("\"renamed\"")
        .assert()
        .success()
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("updated brand in"));

    // Read back via `wcl get` — the round-trip should observe the new value.
    wcl()
        .arg("get")
        .arg(&file)
        .arg("brand")
        .assert()
        .success()
        .stdout(predicate::str::contains("renamed"));
}

#[test]
fn set_updates_nested_field_in_block() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("nested.wcl");
    std::fs::write(
        &file,
        "@schemaless service \"web\" {\n  port = 8080u32\n}\n",
    )
    .expect("write fixture");

    wcl()
        .arg("set")
        .arg(&file)
        .arg("service.port")
        .arg("9090u32")
        .assert()
        .success();

    wcl()
        .arg("get")
        .arg(&file)
        .arg("service.port")
        .assert()
        .success()
        .stdout(predicate::str::contains("9090"));
}

#[test]
fn set_follows_imports_to_the_right_file() {
    // Copy the imports fixture into a tempdir so we can mutate it.
    let tmp = TempDir::new().expect("mkdir tempdir");
    let src_dir = examples_dir().join("imports");
    for entry in std::fs::read_dir(&src_dir).expect("read examples/imports") {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), tmp.path().join(entry.file_name())).expect("copy fixture");
    }
    let main_file = tmp.path().join("main.wcl");
    let shared_file = tmp.path().join("shared.wcl");
    let main_before = std::fs::read_to_string(&main_file).expect("read main");

    // `brand` is declared in shared.wcl, imported by main.wcl. Setting
    // the value via main.wcl must edit shared.wcl, not main.wcl.
    wcl()
        .arg("set")
        .arg(&main_file)
        .arg("shared.brand")
        .arg("\"renamed\"")
        .assert()
        .success()
        // The confirmation names the *imported* file actually edited.
        .stderr(predicate::str::contains("shared.wcl"));

    let main_after = std::fs::read_to_string(&main_file).expect("read main after");
    assert_eq!(
        main_before, main_after,
        "main.wcl should be unchanged when setting an imported field"
    );
    let shared_after = std::fs::read_to_string(&shared_file).expect("read shared after");
    assert!(
        shared_after.contains("brand = \"renamed\""),
        "shared.wcl should have been mutated; got:\n{shared_after}"
    );
}

#[test]
fn set_errors_on_missing_path() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    std::fs::write(&file, "@schemaless name = \"alpha\"\n").expect("write fixture");
    wcl()
        .arg("set")
        .arg(&file)
        .arg("nme")
        .arg("\"new\"")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("no such path"))
        .stderr(predicate::str::contains("did you mean"));
}

#[test]
fn set_errors_when_path_resolves_to_a_block() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    std::fs::write(
        &file,
        "@schemaless service \"web\" {\n  port = 8080u32\n}\n",
    )
    .expect("write fixture");
    wcl()
        .arg("set")
        .arg(&file)
        .arg("service")
        .arg("9090u32")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("only updates leaf field values"));
}

#[test]
fn set_errors_on_invalid_value_expression() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    std::fs::write(&file, "@schemaless brand = \"wcl\"\n").expect("write fixture");
    wcl()
        .arg("set")
        .arg(&file)
        .arg("brand")
        .arg("@@@")
        .assert()
        .code(1);
}

#[test]
fn repl_evaluates_piped_expression() {
    wcl()
        .arg("repl")
        .write_stdin("1 + 2\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("3"));
}

#[test]
fn get_json_outputs_idiomatic_json() {
    // Custom `Value` Serialize impl flattens scalar variants — the
    // string value `"alpha"` should appear bare, not wrapped in
    // `{"Utf8": "alpha"}`.
    wcl()
        .arg("get")
        .arg("--json")
        .arg(examples_dir().join("basic.wcl"))
        .arg("name")
        .assert()
        .success()
        .stdout(predicate::str::contains("\"alpha\""))
        .stdout(predicate::str::contains("Utf8").not());
}

#[test]
fn repl_accepts_multiline_expression() {
    wcl()
        .arg("repl")
        .write_stdin("{\n  let a = 1;\n  let b = 2;\n  a + b\n}\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("3"));
}

#[test]
fn repl_tags_parse_errors_and_keeps_running() {
    // Two lines: a malformed expression then a valid one. The REPL
    // should print a `parse error:` tag for the first and a result
    // for the second — and, because stdin is piped, exit non-zero so
    // scripts can detect the recovered error.
    wcl()
        .arg("repl")
        .write_stdin("@@@\n1 + 2\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("parse error:"))
        .stdout(predicate::str::contains("3"));
}

#[test]
fn repl_piped_eval_error_sets_exit_code() {
    wcl()
        .arg("repl")
        .write_stdin("no_such_name\n")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("eval error:"));
}

#[test]
fn repl_recovers_from_oversized_repeat() {
    wcl()
        .arg("repl")
        .write_stdin("repeat(\"abc\", 9223372036854775807)\nrepeat(\"abc\", 3)\n")
        .assert()
        .code(3)
        .stderr(predicate::str::contains(
            "'repeat': output exceeds the 64 MiB limit",
        ))
        .stderr(predicate::str::contains("panicked").not())
        .stdout("\"abcabcabc\"\n");
}

#[test]
fn repl_quit_after_error_still_fails_piped_session() {
    wcl()
        .arg("repl")
        .write_stdin("@@@\n:q\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("parse error:"));
}

#[test]
fn repl_quits_on_quit_command() {
    wcl().arg("repl").write_stdin(":q\n").assert().success();
}

#[test]
fn repl_resolves_identifiers_against_open_file() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    std::fs::write(&file, "@schemaless port = 9090u32\n").expect("write fixture");
    wcl()
        .arg("repl")
        .arg(&file)
        .write_stdin("port\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("9090"));
}

#[test]
fn check_reports_non_utf8_file_as_io_error() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("bytes.wcl");
    // Bytes that are valid neither UTF-8 nor ASCII: a lone 0xFF.
    std::fs::write(&file, [0xFFu8, 0xFE, 0xFD]).expect("write fixture");
    wcl().arg("check").arg(&file).assert().code(4);
}

#[test]
fn fmt_indent_zero_strips_block_indentation() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    std::fs::write(
        &file,
        "@schemaless\nservice \"web\" {\n  port = 8080u32\n}\n",
    )
    .expect("write fixture");
    let out = wcl()
        .arg("fmt")
        .arg("--indent")
        .arg("0")
        .arg(&file)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).expect("utf8 stdout");
    // With indent=0 the field inside the block sits at column 0.
    assert!(text.contains("\nport = 8080u32"), "got: {text:?}");
}

#[test]
fn get_json_escapes_special_chars_in_strings() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    // Value contains a quote, a backslash and a newline — all must be
    // JSON-escaped by the custom Value serializer.
    std::fs::write(&file, "@schemaless\ntricky = \"a\\\"b\\\\c\\nd\"\n").expect("write fixture");
    let out = wcl()
        .arg("get")
        .arg("--json")
        .arg(&file)
        .arg("tricky")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).expect("utf8 stdout");
    // Must be valid JSON that round-trips to the original string.
    let parsed: serde_json::Value = serde_json::from_str(text.trim()).expect("valid JSON");
    let s = parsed.as_str().expect("JSON string");
    assert_eq!(s, "a\"b\\c\nd");
}

#[test]
fn eval_composes_field_from_let_helpers() {
    // `service.port` is `bump(count)` where `bump` is a global `let`
    // function and `count` is a block-scoped `let` — both resolve in
    // the field expression.
    wcl()
        .arg("eval")
        .arg(examples_dir().join("lets.wcl"))
        .arg("service.port")
        .assert()
        .success()
        .stdout(predicate::str::contains("8003"));
}

#[test]
fn eval_does_not_expose_let_helpers_as_data() {
    // A global `let` is usable in expressions but not addressable as
    // document data.
    wcl()
        .arg("eval")
        .arg(examples_dir().join("lets.wcl"))
        .arg("base_port")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("no such path"));
}

#[test]
fn check_ok_on_lets_example() {
    wcl()
        .arg("check")
        .arg(examples_dir().join("lets.wcl"))
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

// ── stdin input and `check --json` ────────────────────────────────

#[test]
fn check_reads_stdin_with_dash() {
    wcl()
        .arg("check")
        .arg("-")
        .write_stdin("@schemaless name = \"x\"\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn check_json_reports_ok_document() {
    let out = wcl()
        .arg("check")
        .arg("--json")
        .arg("-")
        .write_stdin("@schemaless name = \"x\"\n")
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(v["ok"], serde_json::json!(true));
    assert_eq!(v["file"], serde_json::json!("<stdin>"));
    assert_eq!(v["errors"], serde_json::json!([]));
}

#[test]
fn check_prints_gather_shadow_warning_but_exits_ok() {
    // The fixture's root @document gather field shadows the imported
    // library's `components` — advisory only: stderr warning, exit 0.
    wcl()
        .arg("check")
        .arg(examples_dir().join("warnings/gather_shadow/main.wcl"))
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"))
        .stderr(predicate::str::contains("warning:"))
        .stderr(predicate::str::contains("components"));
}

#[test]
fn check_json_reports_gather_shadow_warning_with_ok_true() {
    let out = wcl()
        .arg("check")
        .arg("--json")
        .arg(examples_dir().join("warnings/gather_shadow/main.wcl"))
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(v["ok"], serde_json::json!(true), "warnings don't gate");
    assert_eq!(v["errors"], serde_json::json!([]));
    let warn = &v["warnings"][0];
    assert_eq!(
        warn["code"],
        serde_json::json!("wcl::eval::schema_violation")
    );
    assert!(
        warn["message"]
            .as_str()
            .is_some_and(|m| m.contains("components")),
        "warning names the shadowed field: {warn}"
    );
}

#[test]
fn check_json_reports_parse_error_with_span() {
    let out = wcl()
        .arg("check")
        .arg("--json")
        .arg("-")
        .write_stdin("name = \u{1}\n")
        .assert()
        .code(1);
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(v["ok"], serde_json::json!(false));
    let err = &v["errors"][0];
    assert_eq!(err["code"], serde_json::json!("wcl::parse"));
    assert!(err["offset"].is_u64(), "span offset present: {err}");
    assert!(err["length"].is_u64(), "span length present: {err}");
}

/// Three items, each with one syntax error, between valid ones.
const THREE_SYNTAX_ERRORS: &str = "a = = 1\nb = 2\nsvc {\n  c = )\n  d = 3\n}\ne = \"open\nf = 4\n";

#[test]
fn every_command_reports_every_syntax_error() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("bad.wcl");
    std::fs::write(&file, THREE_SYNTAX_ERRORS).expect("write fixture");
    for command in ["check", "parse", "fmt"] {
        let out = wcl().arg(command).arg(&file).assert().code(1);
        let stderr = String::from_utf8_lossy(&out.get_output().stderr).to_string();
        for message in [
            "expected value, found '='",
            "expected value, found ')'",
            "newline in string literal",
        ] {
            assert!(stderr.contains(message), "{command}: {message}\n{stderr}");
        }
        assert!(
            out.get_output().stdout.is_empty(),
            "{command} printed output"
        );
    }
    // `fmt --in-place` refuses too, leaving the file as it was.
    wcl()
        .args(["fmt", "--in-place"])
        .arg(&file)
        .assert()
        .code(1);
    assert_eq!(
        std::fs::read_to_string(&file).expect("read back"),
        THREE_SYNTAX_ERRORS
    );
}

#[test]
fn check_json_lists_every_syntax_error() {
    let out = wcl()
        .arg("check")
        .arg("--json")
        .arg("-")
        .write_stdin(THREE_SYNTAX_ERRORS)
        .assert()
        .code(1);
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    let offsets: Vec<u64> = v["errors"]
        .as_array()
        .expect("errors array")
        .iter()
        .map(|e| {
            assert_eq!(e["code"], serde_json::json!("wcl::parse"));
            e["offset"].as_u64().expect("offset")
        })
        .collect();
    assert_eq!(offsets, vec![4, 26, 42]);
}

#[test]
fn check_json_reports_schema_violations_with_exit_2() {
    let out = wcl()
        .arg("check")
        .arg("--json")
        .arg("-")
        .write_stdin("name = \"x\"\n")
        .assert()
        .code(2);
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(v["ok"], serde_json::json!(false));
    assert_eq!(
        v["errors"][0]["code"],
        serde_json::json!("wcl::eval::schema_violation")
    );
}

// ── `check --eval` ─────────────────────────────────────────────────

/// Issue #298's file: no schema violation, but the `ok` field's assert
/// fails — the encoding fields cover 31 bits of a 32-bit instruction.
const P9: &str = r#"type F { name: utf8  hi: u8  lo: u8 }
@block("insn") type I { @inline(0) id: identifier  width: u16  enc: list<F>  @schemaless ok: bool? }
@document type D { @children("insn") insns: list<I> }
insn add {
  width = 32u16
  enc = [ { name: "a", hi: 31u8, lo: 8u8 }, { name: "b", hi: 6u8, lo: 0u8 } ]
  ok = assert(fold(map(self.enc, fn(f: F) -> i64 f.hi - f.lo + 1), 0, fn(a: i64, b: i64) -> i64 a + b) == self.width, "fields do not cover width") == none
}
"#;

fn p9() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("p9.wcl");
    std::fs::write(&file, P9).expect("write fixture");
    (tmp, file)
}

#[test]
fn check_without_eval_passes_a_field_that_fails_to_evaluate() {
    let (_tmp, file) = p9();
    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .code(0)
        .stdout(predicate::str::diff("OK\n"));
}

#[test]
fn check_eval_fails_a_field_that_fails_to_evaluate_with_exit_3() {
    let (_tmp, file) = p9();
    wcl()
        .args(["check", "--eval"])
        .arg(&file)
        .assert()
        .code(3)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("fields do not cover width"))
        .stderr(predicate::str::contains("p9.wcl: 1 evaluation error\n"));
}

#[test]
fn check_eval_reads_stdin_with_dash() {
    wcl()
        .args(["check", "--eval", "-"])
        .write_stdin(P9)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("<stdin>: 1 evaluation error"));
    wcl()
        .args(["check", "--eval", "-"])
        .write_stdin("@schemaless name = \"x\"\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn check_eval_json_lists_evaluation_errors_by_code() {
    let (_tmp, file) = p9();
    let out = wcl()
        .args(["check", "--eval", "--json"])
        .arg(&file)
        .assert()
        .code(3);
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(v["ok"], serde_json::json!(false));
    let errors = v["errors"].as_array().expect("errors array");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(
        errors[0]["code"],
        serde_json::json!("wcl::eval::user_error")
    );
    assert_eq!(
        errors[0]["message"],
        serde_json::json!("error: fields do not cover width")
    );
    assert!(errors[0]["offset"].is_u64(), "span offset present");
}

/// A call whose argument the parameter's type refuses fails at the
/// call, under `get` and under `check --eval` alike.
#[test]
fn a_call_with_a_mistyped_argument_fails_at_the_call() {
    let src = "@document type D { b: u8 }\nfn g(x: u8) -> u8 x\nb = g(\"s\")\n";
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("sig.wcl");
    std::fs::write(&file, src).expect("write fixture");
    let message = "argument 1 ('x') of 'g' expects u8, got utf8";
    wcl()
        .arg("get")
        .arg(&file)
        .arg("b")
        .assert()
        .failure()
        .stderr(predicate::str::contains("wcl::eval::argument_type"))
        .stderr(predicate::str::contains(message));
    wcl()
        .args(["check", "--eval"])
        .arg(&file)
        .assert()
        .code(3)
        .stderr(predicate::str::contains(message))
        .stderr(predicate::str::contains("sig.wcl: 1 evaluation error"));
}

#[test]
fn check_eval_files_a_violation_only_forcing_reveals_as_a_schema_violation() {
    // No variant of `Capacity` has a `size` field. Only forcing `one`
    // dispatches the record, so plain `check` passes it.
    let src = "union Capacity { Fixed { units: u32 } }\n\
               @document type D { one: Capacity }\n\
               one = { size: 3u32 }\n";
    wcl()
        .args(["check", "-"])
        .write_stdin(src)
        .assert()
        .success();
    let out = wcl()
        .args(["check", "--eval", "--json", "-"])
        .write_stdin(src)
        .assert()
        .code(2);
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(
        v["errors"][0]["code"],
        serde_json::json!("wcl::eval::schema_violation")
    );
    wcl()
        .args(["check", "--eval", "-"])
        .write_stdin(src)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("<stdin>: 1 schema violation\n"))
        .stderr(predicate::str::contains("evaluation error").not());
}

#[test]
fn check_eval_exits_2_when_schema_violations_and_evaluation_errors_both_occur() {
    // `stray` is not in the @document schema (a violation); `b` divides
    // by zero.
    // The violation wins the exit code, and each is reported once.
    let src = "@document type D { b: i64 }\nb = 1 / 0\nstray = 1\n";
    let out = wcl()
        .args(["check", "--eval", "-"])
        .write_stdin(src)
        .assert()
        .code(2);
    let stderr = String::from_utf8_lossy(&out.get_output().stderr).to_string();
    assert!(stderr.contains("<stdin>: 1 schema violation\n"), "{stderr}");
    assert!(stderr.contains("<stdin>: 1 evaluation error\n"), "{stderr}");
    assert_eq!(stderr.matches("top-level field 'stray'").count(), 1);

    let out = wcl()
        .args(["check", "--eval", "--json", "-"])
        .write_stdin(src)
        .assert()
        .code(2);
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    let codes: Vec<&str> = v["errors"]
        .as_array()
        .expect("errors array")
        .iter()
        .map(|e| e["code"].as_str().expect("code"))
        .collect();
    assert_eq!(
        codes,
        ["wcl::eval::schema_violation", "wcl::eval::arithmetic"]
    );
}

#[test]
fn fmt_reads_stdin_and_writes_stdout() {
    wcl()
        .arg("fmt")
        .arg("-")
        .write_stdin("@schemaless x = (1+2)*3\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("x = (1 + 2) * 3"));
}

#[test]
fn fmt_rejects_in_place_with_stdin() {
    wcl()
        .arg("fmt")
        .arg("--in-place")
        .arg("-")
        .write_stdin("x = 1\n")
        .assert()
        .code(64)
        .stderr(predicate::str::contains("--in-place"));
}

/// Shared schema + helper for the `wcl diff` integration tests.
const DIFF_SCHEMA: &str = "\
@block(\"domain_entity\") type Entity { @inline(0) id: identifier  name: utf8  status: utf8 }
@block(\"spec\") type Spec { @inline(0) id: identifier  title: utf8 }
@document type M {
  @children(\"domain_entity\") entities: list<Entity>
  @children(\"spec\") specs: list<Spec>
}
";

#[test]
fn diff_reports_added_removed_and_modified_entities() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let old = tmp.path().join("old.wcl");
    let new = tmp.path().join("new.wcl");
    std::fs::write(
        &old,
        format!(
            "{DIFF_SCHEMA}\
             domain_entity \"task\" {{ name = \"Task\"  status = \"draft\" }}\n\
             domain_entity \"user\" {{ name = \"User\"  status = \"done\" }}\n\
             spec \"auth\" {{ title = \"Auth\" }}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        &new,
        format!(
            "{DIFF_SCHEMA}\
             domain_entity \"task\" {{ name = \"Task\"  status = \"active\" }}\n\
             spec \"auth\" {{ title = \"Auth\" }}\n\
             spec \"impl_due_dates\" {{ title = \"Due dates\" }}\n"
        ),
    )
    .unwrap();

    let out = wcl().arg("diff").arg(&old).arg(&new).assert().success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();

    // task: status draft -> active (modified), carrying old/new values;
    // user removed; impl_due_dates added.
    assert!(
        stdout.contains("modified \"domain_entity:task\""),
        "missing modified entity:\n{stdout}"
    );
    assert!(stdout.contains("field \"status\""), "{stdout}");
    assert!(stdout.contains("kind = :changed"), "{stdout}");
    assert!(stdout.contains("old = \"draft\""), "{stdout}");
    assert!(stdout.contains("new = \"active\""), "{stdout}");
    assert!(
        stdout.contains("removed \"domain_entity:user\""),
        "{stdout}"
    );
    assert!(stdout.contains("added \"spec:impl_due_dates\""), "{stdout}");
    // The unchanged spec:auth entity is not reported.
    assert!(!stdout.contains("\"spec:auth\""), "{stdout}");
}

/// `--format` was removed along with the JSON renderer; the WCL tree is the
/// only output.
#[test]
fn diff_rejects_removed_format_flag() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let old = tmp.path().join("old.wcl");
    let new = tmp.path().join("new.wcl");
    std::fs::write(&old, DIFF_SCHEMA).unwrap();
    std::fs::write(&new, DIFF_SCHEMA).unwrap();
    wcl()
        .arg("diff")
        .arg(&old)
        .arg(&new)
        .args(["--format", "json"])
        .assert()
        .code(64)
        .stderr(predicate::str::contains("--format"));
}

#[test]
fn diff_emits_wcl_tree_by_default() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let old = tmp.path().join("old.wcl");
    let new = tmp.path().join("new.wcl");
    std::fs::write(
        &old,
        format!(
            "{DIFF_SCHEMA}\
             domain_entity \"task\" {{ name = \"Task\"  status = \"draft\" }}\n\
             domain_entity \"user\" {{ name = \"User\"  status = \"done\" }}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        &new,
        format!(
            "{DIFF_SCHEMA}\
             domain_entity \"task\" {{ name = \"Task\"  status = \"active\" }}\n\
             spec \"impl\" {{ title = \"Due dates\" }}\n"
        ),
    )
    .unwrap();

    let out = wcl().arg("diff").arg(&old).arg(&new).assert().success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();

    // The default WCL tree carries entity blocks, kind symbols, and values.
    assert!(stdout.contains("modified \"domain_entity:task\""));
    assert!(stdout.contains("kind = :changed"));
    assert!(stdout.contains("old = \"draft\""));
    assert!(stdout.contains("new = \"active\""));
    assert!(stdout.contains("removed \"domain_entity:user\""));
    assert!(stdout.contains("added \"spec:impl\""));

    // The emitted diff must itself be well-formed WCL: feed it back through
    // the formatter (parse-only, no schema) and require success.
    wcl()
        .arg("fmt")
        .arg("-")
        .write_stdin(stdout)
        .assert()
        .success();
}

#[test]
fn diff_ignores_formatting_only_changes() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let old = tmp.path().join("a.wcl");
    let new = tmp.path().join("b.wcl");
    let body =
        format!("{DIFF_SCHEMA}domain_entity \"task\" {{ name = \"Task\"  status = \"draft\" }}\n");
    std::fs::write(&old, &body).unwrap();
    // Same values, different whitespace / line breaks.
    std::fs::write(
        &new,
        body.replace("{ name", "{\n  name")
            .replace("  status", "\n  status"),
    )
    .unwrap();

    wcl()
        .arg("diff")
        .arg(&old)
        .arg(&new)
        .assert()
        .success()
        .stdout(predicate::str::contains("# no changes"));
}

/// `--exit-code` turns "differences found" into exit 5 — not git's 1,
/// which `wcl` already spends on a parse failure.
#[test]
fn diff_exit_code_flag_reports_differences() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let old = tmp.path().join("old.wcl");
    let same = tmp.path().join("same.wcl");
    let new = tmp.path().join("new.wcl");
    let broken = tmp.path().join("broken.wcl");
    let body =
        format!("{DIFF_SCHEMA}domain_entity \"task\" {{ name = \"Task\"  status = \"draft\" }}\n");
    std::fs::write(&old, &body).unwrap();
    std::fs::write(&same, &body).unwrap();
    std::fs::write(&new, body.replace("draft", "active")).unwrap();
    std::fs::write(&broken, "x = = 1\n").unwrap();

    // Without the flag a difference still exits 0.
    wcl().arg("diff").arg(&old).arg(&new).assert().code(0);
    wcl()
        .args(["diff", "--exit-code"])
        .arg(&old)
        .arg(&new)
        .assert()
        .code(5)
        .stdout(predicate::str::contains("modified \"domain_entity:task\""));
    wcl()
        .args(["diff", "--exit-code"])
        .arg(&old)
        .arg(&same)
        .assert()
        .code(0)
        .stdout(predicate::str::contains("# no changes"));
    // Failures keep their own codes under the flag.
    wcl()
        .args(["diff", "--exit-code"])
        .arg(&old)
        .arg(&broken)
        .assert()
        .code(1);
}

/// A top-level field that fails to evaluate is skipped with a warning, the
/// same as a block, rather than dropped silently.
#[test]
fn diff_warns_about_top_level_fields_it_cannot_evaluate() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let old = tmp.path().join("old.wcl");
    let new = tmp.path().join("new.wcl");
    let schema = "@document type D { a: i64  b: i64 }\n";
    std::fs::write(&old, format!("{schema}a = 1\nb = 2\n")).unwrap();
    std::fs::write(&new, format!("{schema}a = 1\nb = 1 / 0\n")).unwrap();
    wcl()
        .arg("diff")
        .arg(&old)
        .arg(&new)
        .assert()
        .code(0)
        .stderr(predicate::str::contains(
            "warning: field 'b' could not be evaluated, skipping",
        ));
}

// ---------------------------------------------------------------------------
// `wcl diff` over git revisions (`<rev>:<path>`). Hermetic: each test builds
// a throwaway repo in a TempDir, shelling out to the same `git` the feature
// uses. Skipped (not failed) when `git` / `tar` aren't on PATH.
// ---------------------------------------------------------------------------

/// True when both `git` and `tar` are available — the git-diff feature needs
/// both (`git archive | tar`).
fn git_and_tar_available() -> bool {
    fn on_path(bin: &str) -> bool {
        std::process::Command::new(bin)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    on_path("git") && on_path("tar")
}

/// Run a git command in `dir`, with inline identity so the test never
/// depends on the machine's global git config.
fn git_in(dir: &std::path::Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .expect("run git")
        .success();
    assert!(ok, "git {args:?} failed");
}

#[test]
fn diff_git_rev_vs_working_tree() {
    if !git_and_tar_available() {
        eprintln!("skipping: git/tar not available");
        return;
    }
    let tmp = TempDir::new().expect("mkdir tempdir");
    let root = tmp.path();
    git_in(root, &["init", "-q"]);
    std::fs::write(
        root.join("config.wcl"),
        format!("{DIFF_SCHEMA}domain_entity \"task\" {{ name = \"Task\"  status = \"draft\" }}\n"),
    )
    .unwrap();
    git_in(root, &["add", "-A"]);
    git_in(root, &["commit", "-qm", "v1"]);
    // Edit the working tree (uncommitted).
    std::fs::write(
        root.join("config.wcl"),
        format!("{DIFF_SCHEMA}domain_entity \"task\" {{ name = \"Task\"  status = \"active\" }}\n"),
    )
    .unwrap();

    wcl()
        .current_dir(root)
        .arg("diff")
        .arg("HEAD:config.wcl")
        .arg("config.wcl")
        .assert()
        .success()
        .stdout(predicate::str::contains("modified \"domain_entity:task\""))
        .stdout(predicate::str::contains("old = \"draft\""))
        .stdout(predicate::str::contains("new = \"active\""));
}

#[test]
fn diff_git_resolves_imports_from_revision() {
    if !git_and_tar_available() {
        eprintln!("skipping: git/tar not available");
        return;
    }
    let tmp = TempDir::new().expect("mkdir tempdir");
    let root = tmp.path();
    git_in(root, &["init", "-q"]);
    // config.wcl imports shared.wcl and reads a value from it; only
    // shared.wcl changes between the two commits.
    std::fs::write(root.join("schema.wcl"), DIFF_SCHEMA).unwrap();
    std::fs::write(
        root.join("shared.wcl"),
        "@schemaless\nshared_status = \"draft\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("config.wcl"),
        "import \"schema.wcl\"\n\
         import \"shared.wcl\"\n\
         domain_entity \"task\" { name = \"Task\"  status = shared_status }\n",
    )
    .unwrap();
    git_in(root, &["add", "-A"]);
    git_in(root, &["commit", "-qm", "v1"]);
    std::fs::write(
        root.join("shared.wcl"),
        "@schemaless\nshared_status = \"active\"\n",
    )
    .unwrap();
    git_in(root, &["commit", "-qam", "v2"]);

    // config.wcl is byte-identical across commits; the only change is the
    // imported value, so the diff must reflect the *revision's* import.
    wcl()
        .current_dir(root)
        .arg("diff")
        .arg("HEAD~1:config.wcl")
        .arg("HEAD:config.wcl")
        .assert()
        .success()
        .stdout(predicate::str::contains("modified \"domain_entity:task\""))
        .stdout(predicate::str::contains("old = \"draft\""))
        .stdout(predicate::str::contains("new = \"active\""));
}

#[test]
fn diff_git_bad_revision_errors() {
    if !git_and_tar_available() {
        eprintln!("skipping: git/tar not available");
        return;
    }
    let tmp = TempDir::new().expect("mkdir tempdir");
    let root = tmp.path();
    git_in(root, &["init", "-q"]);
    std::fs::write(root.join("config.wcl"), format!("{DIFF_SCHEMA}\n")).unwrap();
    git_in(root, &["add", "-A"]);
    git_in(root, &["commit", "-qm", "v1"]);

    wcl()
        .current_dir(root)
        .arg("diff")
        .arg("no-such-rev:config.wcl")
        .arg("config.wcl")
        .assert()
        .code(4); // EXIT_IO
}

/// A document that imports the wdoc stdlib and feeds a concrete-kind
/// `@children` slot from a `wdoc_repeater` — the shape that forces the
/// CLI to open with wdoc's expander registered, not a bare environment.
const EXPANDER_DOC: &str = r#"import <wdoc.wcl>

@document("cli_demo") type CliDemo { @children("deck") decks: list<Deck> }
@block("deck") type Deck { @inline(0) name: identifier  @children("card") cards: list<Card> }
@block("card") type Card { @inline(0) id: identifier  title: utf8 }

deck main {
  card literal { title = "a literal card" }
  wdoc_repeater { each = ["one", "two"]  as = :m
    card $"g_${m}" { title = $"generated ${m}" }
  }
}
"#;

fn expander_doc() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("decks.wcl");
    std::fs::write(&file, EXPANDER_DOC).expect("write fixture");
    (tmp, file)
}

#[test]
fn check_accepts_a_repeater_generating_children() {
    // `@contextual` exempts the repeater from `deck`'s child-kind list,
    // and the expander supplies the generated cards.
    let (_tmp, file) = expander_doc();
    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn check_eval_does_not_force_a_repeater_body() {
    // The repeater's body reads `m`, bound only when the expander runs:
    // forced in place it would fail, so `--eval` leaves it alone.
    let (_tmp, file) = expander_doc();
    wcl()
        .args(["check", "--eval"])
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn eval_resolves_through_expander_generated_children() {
    // The generated card is addressable exactly like the literal one —
    // which only holds if `wcl eval` / `wcl get` opened the document
    // with the environment that registers wdoc's expander.
    let (_tmp, file) = expander_doc();
    wcl()
        .arg("get")
        .arg(&file)
        .arg("decks.main.cards.g_two.title")
        .assert()
        .success()
        .stdout(predicate::str::contains("generated two"));
    wcl()
        .arg("eval")
        .arg(&file)
        .arg("decks.main.cards.literal.title")
        .assert()
        .success()
        .stdout(predicate::str::contains("a literal card"));
}

/// A wdoc document declaring a component and instantiating it. Slot
/// checking rides the language's `@declares_kind` derivation: the kind
/// `metric_card` is declared by an *instance* (`wdoc_component`), and
/// `wcl check` schemas it like any other block.
const COMPONENT_DOC: &str = r#"import <wdoc.wcl>

wdoc_component metric_card {
  wdoc_slot label
  wdoc_slot status { default = "ok" }
  wdoc_body {
    p $"${label}"
  }
}

page dash {
  metric_card { label = "CPU" }
}
"#;

fn component_doc(body: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("doc.wcl");
    std::fs::write(&file, body).expect("write fixture");
    (tmp, file)
}

/// A component body and a repeater body only evaluate once expanded, so
/// `wcl parse` marks their values deferred and does not fail on them.
#[test]
fn parse_defers_template_bodies_instead_of_failing() {
    for (_tmp, file) in [component_doc(COMPONENT_DOC), expander_doc()] {
        wcl()
            .arg("parse")
            .arg(&file)
            .assert()
            .success()
            .stdout(predicate::str::contains("<deferred: "))
            .stdout(predicate::str::contains("<error: ").not())
            .stderr(predicate::str::is_empty());
    }
}

#[test]
fn check_accepts_a_filled_component_instance() {
    let (_tmp, file) = component_doc(COMPONENT_DOC);
    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn check_reports_an_unknown_component_slot() {
    // The regression guard: a typo'd slot must not pass silently.
    let (_tmp, file) = component_doc(&COMPONENT_DOC.replace("label = \"CPU\"", "labell = \"CPU\""));
    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "field 'labell' is not declared by schema 'metric_card'",
        ));
}

#[test]
fn check_reports_a_missing_required_component_slot() {
    // `label` has no default, so an instance must supply it; `status`
    // has one, so its absence is fine.
    let (_tmp, file) = component_doc(&COMPONENT_DOC.replace(" label = \"CPU\" ", " "));
    wcl()
        .arg("check")
        .arg(&file)
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "block 'metric_card' is missing required field 'label'",
        ))
        .stderr(predicate::str::contains("status").not());
}

// ---------------------------------------------------------------------------
// `WCL_PROFILE` — the call-tree profiler, moved off `--profile` and onto an
// environment variable because it exists to debug `wcl` itself.
// ---------------------------------------------------------------------------

/// The flag it replaced is gone from every subcommand that carried it.
#[test]
fn profile_flag_is_rejected() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("a.wcl");
    std::fs::write(&file, "x = 1\n").unwrap();
    for args in [vec!["parse"], vec!["eval"]] {
        let mut cmd = wcl();
        cmd.args(&args).arg(&file);
        if args[0] == "eval" {
            cmd.arg("x");
        }
        cmd.arg("--profile")
            .assert()
            .code(64)
            .stderr(predicate::str::contains("--profile"));
    }
}

#[test]
fn profile_env_emits_a_profile_on_stderr() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("a.wcl");
    std::fs::write(&file, "@document type D { x: i64 }\nx = 1\n").unwrap();
    wcl()
        .env("WCL_PROFILE", "1")
        .arg("parse")
        .arg(&file)
        .assert()
        .success()
        // The profile is JSON on stderr; stdout stays the document dump.
        .stderr(predicate::str::contains("{"));
}

#[test]
fn profile_env_off_emits_nothing_extra() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("a.wcl");
    std::fs::write(&file, "@document type D { x: i64 }\nx = 1\n").unwrap();
    for value in ["0", "false", ""] {
        wcl()
            .env("WCL_PROFILE", value)
            .arg("parse")
            .arg(&file)
            .assert()
            .success()
            .stderr(predicate::str::is_empty());
    }
}

/// A typo'd value is an error, not a silent no-op — otherwise a broken
/// profiler and a misspelled variable look identical.
#[test]
fn profile_env_rejects_an_unrecognized_value() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let file = tmp.path().join("a.wcl");
    std::fs::write(&file, "x = 1\n").unwrap();
    wcl()
        .env("WCL_PROFILE", "on")
        .arg("parse")
        .arg(&file)
        .assert()
        .code(64)
        .stderr(predicate::str::contains("WCL_PROFILE"));
}

// ---------------------------------------------------------------------------
// Schema errors render against the file they were raised in.
// ---------------------------------------------------------------------------

/// A root that imports a schema and a data file whose server block has a
/// type error, an unknown field and a missing required field.
fn tree_with_errors_in_an_import() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("types.wcl"),
        "@block(\"server\", required_fields = [\"host\"])\n\
         type Server {\n  port: u16\n  host: utf8\n}\n\
         @document type Root { @children(\"server\") servers: list<Server> }\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("data.wcl"),
        "// data\n\nserver web {\n  port = \"eighty\"\n  colour = \"red\"\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("main.wcl"),
        "import \"./types.wcl\"\nimport \"./data.wcl\"\n",
    )
    .unwrap();
    dir
}

#[test]
fn check_renders_an_imported_files_schema_errors_against_that_file() {
    let dir = tree_with_errors_in_an_import();
    wcl()
        .arg("check")
        .arg(dir.path().join("main.wcl"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("data.wcl:4:3]"))
        .stderr(predicate::str::contains("port = \"eighty\""))
        .stderr(predicate::str::contains("data.wcl:5:3]"))
        .stderr(predicate::str::contains("data.wcl:3:1]"));
}

#[test]
fn check_json_names_the_file_of_each_error() {
    let dir = tree_with_errors_in_an_import();
    let main = dir.path().join("main.wcl");
    let output = wcl()
        .args(["check", "--json"])
        .arg(&main)
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&output).expect("JSON report");
    assert_eq!(report["file"], main.display().to_string());
    let errors = report["errors"].as_array().expect("errors array");
    assert_eq!(errors.len(), 3, "{report:#}");
    let data = dir.path().join("data.wcl").canonicalize().unwrap();
    let text = std::fs::read_to_string(&data).unwrap();
    for error in errors {
        let file = PathBuf::from(error["file"].as_str().expect("file on every error"));
        assert_eq!(file.canonicalize().unwrap(), data, "{error:#}");
        // The offsets index into that file's text.
        let offset = error["offset"].as_u64().unwrap() as usize;
        let at = &text[offset..];
        assert!(
            ["port", "colour", "server"]
                .iter()
                .any(|start| at.starts_with(start)),
            "{error:#}"
        );
    }
}

/// A unit the field's type does not declare fails `check` (exit 2), with
/// the read's own code — at the top level and in a nested block alike.
#[test]
fn check_rejects_a_unit_the_type_does_not_declare() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let src = tmp.path().join("units.wcl");
    std::fs::write(
        &src,
        "@block(\"t\") type T { @inline(0) id: identifier\n a: u32 }\n\
         @document type D { b: u32\n big: f64\n @children(\"t\") ts: list<T> }\n\
         b = 5km\nbig = 1e39\nt x { a = 5km }\n",
    )
    .expect("write fixture");
    wcl()
        .arg("check")
        .arg(&src)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("wcl::eval::unit_no_match"))
        .stderr(predicate::str::contains("'km' is not a unit of type 'u32'"))
        .stderr(predicate::str::contains(
            "scientific notation needs a decimal point: write 1.0e39",
        ))
        .stderr(predicate::str::contains("3 schema violations"));
}

/// Connection statements an in-block `import` splices in are reported
/// against the fragment, in `--json` too, and reading the projection fails
/// with the same violation instead of returning the edges.
#[test]
fn in_block_imported_connections_are_checked_against_the_fragment() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    std::fs::write(
        &main,
        "symbol_set EdgeKind { uses  depends_on }\n\
         connection DependsOn: Service -> Service : EdgeKind\n\
         @block(\"service\") type Service { @inline(0) id: identifier }\n\
         @block(\"graph\") type Graph {\n  @inline(0) id: identifier\n  \
         @children(\"service\") services: list<Service>\n  \
         @connections(DependsOn) edges: list<DependsOn>\n}\n\
         @document type Config { @children(\"graph\") graphs: list<Graph> }\n\
         graph g {\n  service web {}\n  service db {}\n  import \"./frag.wcl\"\n}\n",
    )
    .expect("write main fixture");
    std::fs::write(
        tmp.path().join("frag.wcl"),
        "// fragment\nservice cache {}\nweb -> db :bogus\nweb -> nowhere :uses\n",
    )
    .expect("write fragment fixture");

    let out = wcl()
        .args(["check", "--json"])
        .arg(&main)
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).expect("check --json prints JSON");
    let errors = report["errors"].as_array().expect("errors array");
    assert_eq!(errors.len(), 2, "{report:#}");
    for error in errors {
        let file = error["file"].as_str().expect("each error names its file");
        assert!(file.ends_with("frag.wcl"), "{report:#}");
    }

    wcl()
        .arg("get")
        .arg(&main)
        .arg("graphs.g.edges")
        .assert()
        .code(3)
        .stderr(predicate::str::contains(
            "connection kind ':bogus' is not a member of 'EdgeKind'",
        ))
        .stderr(predicate::str::contains("frag.wcl:3:11]"));
}

/// An error raised inside a function imported from another file is drawn
/// from that file, not from the caller.
#[test]
fn an_error_in_an_imported_function_renders_against_its_file() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let main = tmp.path().join("main.wcl");
    std::fs::write(
        &main,
        "import \"./lib.wcl\"\n@document type D { a: i64 }\na = check(-1)\n",
    )
    .expect("write main fixture");
    std::fs::write(
        tmp.path().join("lib.wcl"),
        "// padding\n// padding\nlet check = fn(x: i64) -> i64 if x < 0 { error(\"negative!\") } else { x }\n",
    )
    .expect("write lib fixture");
    for command in ["get", "parse"] {
        let mut cmd = wcl();
        cmd.arg(command).arg(&main);
        if command == "get" {
            cmd.arg("a");
        }
        cmd.assert()
            .code(3)
            .stderr(predicate::str::contains("error: negative!"))
            .stderr(predicate::str::contains("lib.wcl:3:"))
            .stderr(predicate::str::contains("error raised here"));
    }
}

#[test]
fn diff_exit_code_reports_an_incomplete_comparison() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let old = tmp.path().join("old.wcl");
    let new = tmp.path().join("new.wcl");
    std::fs::write(&old, "@schemaless y = 1 / 0\n").expect("write old");
    std::fs::write(&new, "@schemaless y = 2\n").expect("write new");
    wcl()
        .args(["diff", "--exit-code"])
        .arg(&old)
        .arg(&new)
        .assert()
        .code(3)
        .stdout(predicate::str::contains("# no changes"));
    wcl().arg("diff").arg(&old).arg(&new).assert().success();
}

fn repl(input: &str) -> assert_cmd::assert::Assert {
    wcl().arg("repl").write_stdin(input).assert()
}

#[test]
fn repl_reports_input_left_unfinished_at_eof() {
    repl("(1 + 2\n")
        .code(1)
        .stderr(predicate::str::contains("parse error:"));
}

#[test]
fn repl_ignores_quotes_and_brackets_in_comments() {
    repl("1 + 1 // say \"hi (\n2 + 2 # and [\n// only \" a comment\n3 + 3\n")
        .success()
        .stdout("2\n4\n6\n");
}

#[test]
fn repl_reads_a_heredoc() {
    repl("<<E\nab (\nE\n1 + 1\n")
        .success()
        .stdout(predicate::str::contains("ab ("))
        .stdout(predicate::str::ends_with("2\n"));
}
