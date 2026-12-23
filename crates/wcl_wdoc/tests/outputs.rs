//! The files a site writes beside its pages: `output` blocks.

use std::fs;

use tempfile::TempDir;
use wcl_wdoc::build;

/// Build a blog of two posts whose site block holds `site`.
fn blog(site: &str) -> (TempDir, Result<usize, String>) {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wcl");
    let source = format!(
        r#"import <wdoc.wcl>
@block("post")
type Post extends Page {{ date: utf8  summary: utf8? }}
let posts = fn(c: SiteCtx) -> list<FeedItem>
  map(pages_of(c.pages, :post), fn(p: PageRef) -> FeedItem {{
    {{ title: p.title, href: p.href, date: p.data.date, summary: p.data.summary }}
  }})
site {{
  title = "A & B"
{site}
}}
page index {{ p "Home" }}
post "blog/one" {{
  title = "One"
  date = "2026-01-05"
  summary = "The <first>."
}}
post "blog/index" {{
  title = "Two"
  date = "2026-02-01T09:30:00+01:00"
}}
"#
    );
    fs::write(&file, source).unwrap();
    let built = build(&file, &dir.path().join("out"), None).map_err(|e| e.render_plain());
    (dir, built)
}

fn read(dir: &TempDir, file: &str) -> String {
    fs::read_to_string(dir.path().join("out").join(file)).unwrap()
}

#[test]
fn a_site_writes_a_feed_and_a_sitemap() {
    let (dir, built) = blog(
        r#"  base_url = "https://example.org/b"
  lang = "en"
  output "feed.xml" { render = fn(c: SiteCtx) -> list<Xml> rss(c, posts(c)) }
  output "sitemap.xml" { render = sitemap }"#,
    );
    built.unwrap();
    assert_eq!(
        read(&dir, "feed.xml"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\"><channel>\
         <title>A &amp; B</title><link>https://example.org/b/</link>\
         <description>A &amp; B</description><language>en</language>\
         <item><title>One</title><link>https://example.org/b/blog/one.html</link>\
         <guid>https://example.org/b/blog/one.html</guid>\
         <pubDate>Mon, 05 Jan 2026 00:00:00 +0000</pubDate>\
         <description>The &lt;first&gt;.</description></item>\
         <item><title>Two</title><link>https://example.org/b/blog/</link>\
         <guid>https://example.org/b/blog/</guid>\
         <pubDate>Sun, 01 Feb 2026 09:30:00 +0100</pubDate></item></channel></rss>\n"
    );
    assert_eq!(
        read(&dir, "sitemap.xml"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\
         <url><loc>https://example.org/b/</loc></url>\
         <url><loc>https://example.org/b/blog/one.html</loc></url>\
         <url><loc>https://example.org/b/blog/</loc></url></urlset>\n"
    );
}

#[test]
fn a_site_writes_text_and_json() {
    let (dir, built) = blog(
        r#"  output "robots.txt" { render = fn(c: SiteCtx) -> utf8 $"Host: ${c.title}\n" }
  output "api/posts.json" { render = fn(c: SiteCtx) -> list<FeedItem> posts(c) }"#,
    );
    built.unwrap();
    assert_eq!(read(&dir, "robots.txt"), "Host: A & B\n");
    let json: serde_json::Value = serde_json::from_str(&read(&dir, "api/posts.json")).unwrap();
    assert_eq!(json[0]["href"], "blog/one.html");
    assert_eq!(json[1]["summary"], serde_json::Value::Null);
}

#[test]
fn a_wrong_output_stops_the_build() {
    let fail = |site: &str| blog(site).1.unwrap_err();
    for (site, want) in [
        (
            r#"output "../x" { render = fn(c: SiteCtx) -> utf8 "" }"#,
            "output \"../x\": the path is",
        ),
        (
            r#"output "blog/one.html" { render = fn(c: SiteCtx) -> utf8 "" }"#,
            "already writes a file there",
        ),
        (
            r#"output "x.txt" { render = fn(c: SiteCtx) -> i64 3 }"#,
            "returned a value of type i64",
        ),
        (
            r#"output "x.html" { render = fn(c: SiteCtx) -> list<Html> html { p "x" } }"#,
            "write a `page` with a `template`",
        ),
        (
            r#"output "x.xml" { render = fn(c: SiteCtx) -> list<Xml> xml { item; item } }"#,
            "one element at the top, not 2",
        ),
        (
            r#"output "x.xml" { render = fn(c: SiteCtx) -> list<Xml> xml { itme } }"#,
            "'itme' is not a known element",
        ),
        (
            r#"output "sitemap.xml" { render = sitemap }"#,
            "set `base_url` on the `site` block",
        ),
    ] {
        let error = fail(site);
        let flat = error
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace("│ ", "");
        assert!(flat.contains(want), "{want}: {error}");
    }
}
