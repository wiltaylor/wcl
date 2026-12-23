//! `wcl wdoc serve` against a real folder: a saved file reaches the output
//! without a request.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// Longer than any rebuild of these sites takes, also on a busy machine.
const PATIENCE: Duration = Duration::from_secs(30);

const MAIN: &str = r#"
import <wdoc.wcl>
import "../kits/acme/kit.wcl"
import "./pages/*.wcl"
site { kit = :acme  title = "Docs" }
"#;

const KIT: &str = r#"
import <wdoc.wcl>
kit acme { default_template = :acme  assets = ["static"] }
template acme {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html { main { ...slot(c, :content) } }
}
"#;

struct Server {
    child: Child,
    dir: TempDir,
    log: Receiver<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// Serve `site/main.wcl` of a folder that has a kit beside `site`.
    fn start(flags: &[&str]) -> Self {
        let dir = TempDir::new().expect("tempdir");
        for (file, text) in [
            ("site/main.wcl", MAIN),
            ("site/pages/index.wcl", "page index { p \"first\" }\n"),
            ("site/notes.txt", "not part of the site"),
            ("kits/acme/kit.wcl", KIT),
            ("kits/acme/static/acme.css", "/* first */"),
        ] {
            write(&dir.path().join(file), text);
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_wcl"))
            .args(["wdoc", "serve", "site/main.wcl", "--out", "site/out"])
            .args(["--addr", "127.0.0.1:0"])
            .args(flags)
            .current_dir(dir.path())
            // Held open: a closed stdin ends the console thread, no more.
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn wcl");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, log) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let server = Server { child, dir, log };
        server.wait_for("rendered 1 page");
        // The watcher starts right after the first build and says nothing.
        std::thread::sleep(Duration::from_millis(500));
        server
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }

    fn edit(&self, file: &str, text: &str) {
        write(&self.path(file), text);
    }

    /// Read the log up to a line that contains `want`, and return that line.
    fn wait_for(&self, want: &str) -> String {
        let end = Instant::now() + PATIENCE;
        let mut seen = Vec::new();
        while let Ok(line) = self
            .log
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            if line.contains(want) {
                return line;
            }
            seen.push(line);
        }
        panic!("no \"{want}\" in the log: {seen:#?}");
    }

    fn output(&self, file: &str) -> String {
        std::fs::read_to_string(self.path("site/out").join(file)).unwrap_or_default()
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

#[test]
fn a_saved_file_rebuilds_what_it_reaches() {
    let server = Server::start(&[]);

    // A page: only that page.
    server.edit("site/pages/index.wcl", "page index { p \"second\" }\n");
    assert!(server.wait_for("rebuilt").contains("1 page (index)"));
    assert!(server.output("index.html").contains("second"));

    // A new file that a folder import picks up.
    server.edit("site/pages/more.wcl", "page more { p \"more\" }\n");
    assert!(server.wait_for("rebuilt").contains("2 pages (full)"));
    assert!(server.output("more.html").contains("more"));

    // A file that is not WCL, in a kit outside the document's folder.
    server.edit("kits/acme/static/acme.css", "/* second */");
    server.wait_for("rebuilt");
    assert_eq!(server.output("static/acme.css"), "/* second */");

    // A mistake, and the correction. The page saved with the mistake is
    // rendered too.
    server.edit("site/pages/more.wcl", "page more { p \"later\" }\npage {");
    server.wait_for("rebuild failed");
    server.edit("site/pages/more.wcl", "page more { p \"later\" }\n");
    server.wait_for("rebuilt");
    assert!(server.output("more.html").contains("later"));

    // Neither a file the site does not use nor the output starts a build.
    server.edit("site/notes.txt", "changed");
    server.edit("site/out/copy.wcl", "page copy { }");
    std::thread::sleep(Duration::from_millis(700));
    let after: Vec<String> = server.log.try_iter().collect();
    assert!(after.is_empty(), "{after:#?}");
}

#[test]
fn manual_waits_for_a_request() {
    let mut server = Server::start(&["--manual"]);
    server.edit("site/pages/index.wcl", "page index { p \"second\" }\n");
    server.wait_for("1 file change pending");
    assert!(server.output("index.html").contains("first"));

    use std::io::Write as _;
    let stdin = server.child.stdin.as_mut().expect("stdin");
    stdin.write_all(b"\n").expect("press Enter");
    assert!(server.wait_for("rebuilt").contains("1 page (index)"));
    assert!(server.output("index.html").contains("second"));
}
