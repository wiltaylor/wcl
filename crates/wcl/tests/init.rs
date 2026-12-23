//! `wcl init`: templates, answers and the destination it writes.

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

#[path = "../../wcl_wdoc/tests/support/page.rs"]
mod page;

use page::read_page;

fn wcl() -> Command {
    Command::cargo_bin("wcl").expect("wcl binary built")
}

#[test]
fn list_shows_builtin_templates() {
    wcl()
        .args(["init", "--list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("minimal"))
        .stdout(predicate::str::contains("page"))
        .stdout(predicate::str::contains("book"))
        .stdout(predicate::str::contains("blog"))
        .stdout(predicate::str::contains("presentation"));
}

/// Each multi-folder template scaffolds the expected tree, substitutes the
/// project name into the site title, validates with `wcl check`, and builds
/// with `wcl wdoc build`.
#[test]
fn multifolder_templates_scaffold_check_and_build() {
    for template in ["page", "book", "presentation"] {
        let tmp = TempDir::new().expect("mkdir tempdir");
        let dest = tmp.path().join("proj");
        wcl()
            .args(["init", template])
            .arg(&dest)
            .args(["-D", "name=Demo Project", "--defaults"])
            .assert()
            .success();

        // The four-file, three-folder layout.
        for rel in [
            "main.wcl",
            "schema/main.wcl",
            "data/main.wcl",
            "wdoc/main.wcl",
        ] {
            assert!(dest.join(rel).exists(), "{template}: missing {rel}");
        }
        let main = std::fs::read_to_string(dest.join("main.wcl")).expect("read main.wcl");
        assert!(
            main.contains("title = \"Demo Project\""),
            "{template}: site title not substituted: {main}"
        );

        // The generated project validates and builds.
        wcl()
            .arg("check")
            .arg(dest.join("main.wcl"))
            .assert()
            .success();
        wcl()
            .args(["wdoc", "build"])
            .arg(dest.join("main.wcl"))
            .arg("--out")
            .arg(dest.join("_site"))
            .assert()
            .success()
            .stdout(predicate::str::contains("page"));
    }
}

/// The `website` scaffold has its own layout (a custom raw-HTML template +
/// structured design rules + a shipped script), so it gets a dedicated check rather than the shared
/// multi-folder loop above.
#[test]
fn init_website_scaffold_checks_and_builds() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let dest = tmp.path().join("proj");
    wcl()
        .args(["init", "website"])
        .arg(&dest)
        .args(["-D", "name=Acme Co", "--defaults"])
        .assert()
        .success();

    for rel in [
        "main.wcl",
        "theme.wcl",
        "components.wcl",
        "content.wcl",
        "assets/app.js",
    ] {
        assert!(dest.join(rel).exists(), "website: missing {rel}");
    }
    let main = std::fs::read_to_string(dest.join("main.wcl")).expect("read main.wcl");
    assert!(
        main.contains("title        = \"Acme Co\""),
        "website: site title not substituted: {main}"
    );

    wcl()
        .arg("check")
        .arg(dest.join("main.wcl"))
        .assert()
        .success();
    wcl()
        .args(["wdoc", "build"])
        .arg(dest.join("main.wcl"))
        .arg("--out")
        .arg(dest.join("_site"))
        .assert()
        .success();

    // The build emits the structured design rules, wires the script into
    // <head>, and slots the page's regions + content into the custom layout.
    let html = read_page(dest.join("_site/index.html")).expect("read index.html");
    assert!(
        html.contains(".nav { display: flex;") && html.contains("assets/app.js"),
        "website: design rules or script missing: {html}"
    );
    assert!(
        html.contains("Build something great"),
        "website: hero component not rendered: {html}"
    );
    assert!(
        dest.join("_site/assets/app.js").exists(),
        "website: assets folder not copied into the build"
    );
}

/// The `blog` scaffold: a new file in `posts/` reaches the front page, its
/// tag page and the feed, and the design comes from the kit.
#[test]
fn init_blog_scaffold_builds_and_picks_up_a_new_post() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let dest = tmp.path().join("proj");
    wcl()
        .args(["init", "blog"])
        .arg(&dest)
        .args(["-D", "name=Field Notes", "--defaults"])
        .assert()
        .success();
    std::fs::write(
        dest.join("posts/third.wcl"),
        "post \"posts/third\" {\n  title = \"A third\"\n  date = \"2026-02-01\"\n  \
         tags = [\"New Things\"]\n  summary = \"It is new.\"\n  p \"Text.\"\n}\n",
    )
    .expect("write post");
    wcl()
        .args(["check", "--eval"])
        .arg(dest.join("main.wcl"))
        .assert()
        .success();
    wcl()
        .args(["wdoc", "build"])
        .arg(dest.join("main.wcl"))
        .arg("--out")
        .arg(dest.join("_site"))
        .assert()
        .success()
        .stderr(predicate::str::contains("warning").not());

    let site = dest.join("_site");
    let front = read_page(site.join("index.html")).expect("read index.html");
    let (new, old) = (front.find("A third"), front.find("Changing the design"));
    assert!(new.is_some() && new < old, "newest first: {front}");
    assert!(front.contains("Field Notes") && front.contains("1 February 2026"));
    let post = read_page(site.join("posts/third.html")).expect("read the post");
    assert!(post.contains("href=\"../tags/new-things.html\""), "{post}");
    assert!(site.join("tags/new-things.html").exists());
    let feed = std::fs::read_to_string(site.join("feed.xml")).expect("read feed.xml");
    assert!(
        feed.contains("https://example.org/posts/third.html"),
        "{feed}"
    );
}

#[test]
fn init_minimal_with_default_answer() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let dest = tmp.path().join("proj");
    wcl()
        .args(["init", "minimal"])
        .arg(&dest)
        .arg("--defaults")
        .assert()
        .success();
    let main = std::fs::read_to_string(dest.join("main.wcl")).expect("main.wcl written");
    // The `name` property's default flows through `answer("name")`.
    assert!(main.starts_with("// my-project"), "got: {main}");
}

#[test]
fn init_define_overrides_default() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let dest = tmp.path().join("proj");
    wcl()
        .args(["init", "minimal"])
        .arg(&dest)
        .args(["-D", "name=acme", "--defaults"])
        .assert()
        .success();
    let main = std::fs::read_to_string(dest.join("main.wcl")).expect("main.wcl written");
    assert!(main.starts_with("// acme"), "got: {main}");
    // The generated project is itself valid WCL.
    wcl()
        .arg("check")
        .arg(dest.join("main.wcl"))
        .assert()
        .success();
}

/// `--answers` was removed; `-D` is the only non-interactive answer source.
#[test]
fn init_rejects_removed_answers_flag() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let answers = tmp.path().join("answers.wcl");
    std::fs::write(&answers, "name = \"from-wcl\"\n").expect("write answers");
    wcl()
        .args(["init", "minimal"])
        .arg(tmp.path().join("proj"))
        .arg("--answers")
        .arg(&answers)
        .arg("--defaults")
        .assert()
        .code(64)
        .stderr(predicate::str::contains("--answers"));
}

/// The replacement for an answer file: repeated `-D key=value`.
#[test]
fn init_reads_defines_without_prompting() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let dest = tmp.path().join("proj");
    wcl()
        .args(["init", "minimal"])
        .arg(&dest)
        .args(["-D", "name=from-define", "--defaults"])
        .assert()
        .success();
    let main = std::fs::read_to_string(dest.join("main.wcl")).expect("main.wcl written");
    assert!(main.starts_with("// from-define"), "got: {main}");
}

#[test]
fn init_refuses_nonempty_dest_without_force() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let dest = tmp.path().join("proj");
    std::fs::create_dir_all(&dest).expect("mkdir dest");
    std::fs::write(dest.join("keep.txt"), "x").expect("write file");
    wcl()
        .args(["init", "minimal"])
        .arg(&dest)
        .arg("--defaults")
        .assert()
        .code(4)
        .stderr(predicate::str::contains("not empty"));
    // `--force` writes into the existing directory.
    wcl()
        .args(["init", "minimal"])
        .arg(&dest)
        .args(["--defaults", "--force"])
        .assert()
        .success();
    assert!(dest.join("main.wcl").exists());
}

/// A template folder under `$XDG_DATA_HOME/wcl/templates/<name>` is listed
/// by `--list` and usable by name.
#[test]
fn init_resolves_user_template_from_xdg_data_dir() {
    let xdg = TempDir::new().expect("mkdir tempdir");
    let tdir = xdg.path().join("wcl").join("templates").join("greeting");
    std::fs::create_dir_all(&tdir).expect("mkdir template dir");
    std::fs::write(
        tdir.join("template.wcl"),
        "import <scaffold.wcl>\n\
         property \"who\" { default = \"world\" }\n\
         file \"hello.txt\" { content = $<<H\nHello, ${answer(\"who\")}!\nH\n }\n",
    )
    .expect("write manifest");

    // Listed under the user-templates section.
    wcl()
        .args(["init", "--list"])
        .env("XDG_DATA_HOME", xdg.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("greeting"));

    // Usable by name; the answer is substituted.
    let out = TempDir::new().expect("mkdir tempdir");
    let dest = out.path().join("proj");
    wcl()
        .args(["init", "greeting"])
        .arg(&dest)
        .args(["-D", "who=WCL", "--defaults"])
        .env("XDG_DATA_HOME", xdg.path())
        .assert()
        .success();
    let hello = std::fs::read_to_string(dest.join("hello.txt")).expect("hello.txt written");
    assert_eq!(hello.trim(), "Hello, WCL!");
}

#[test]
fn init_unknown_template_errors() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    wcl()
        .args(["init", "definitely-not-a-template"])
        .arg(tmp.path().join("proj"))
        .arg("--defaults")
        .assert()
        .code(4)
        .stderr(predicate::str::contains("unknown template"));
}

#[test]
fn a_define_naming_no_property_is_a_usage_error() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let dest = tmp.path().join("proj");
    wcl()
        .args(["init", "minimal"])
        .arg(&dest)
        .args(["-D", "nmae=x", "--defaults"])
        .assert()
        .code(64)
        .stderr(predicate::str::contains("nmae"))
        .stderr(predicate::str::contains("it declares: name"));
    assert!(!dest.exists());
}
