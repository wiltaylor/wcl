//! Where each page lives, and what a URL written on it means.
//!
//! Every URL wdoc builds counts from the site's output folder, whichever page
//! it lands on: `blog/first.html`, `_wdoc/icons.svg`, `../index.html` out of a
//! site's own folder. That keeps the values templates read (`p.href`, a menu
//! entry) the same on every page. The page writer then turns them into real
//! relative URLs for the folder the page is written to, through
//! [`relativize_html`] — the one place that knows how deep a page sits.
//!
//! The same rule covers what an author writes: a relative URL counts from the
//! site's folder. One that starts with `./` or `../` counts from the page
//! itself, and is left alone. [`ROOT`] marks a URL that must count from the
//! site's folder though it starts with `../`.

use std::borrow::Cow;

/// The prefix that says "from the site's output folder" outright. Only needed
/// in front of `../`, but legal in front of any path.
const ROOT: &str = "~/";

/// The output file of page `name`, from the site's output folder.
pub(crate) fn page_href(name: &str) -> String {
    format!("{name}.html")
}

/// The Markdown output file of page `name`, from the site's output folder.
pub(crate) fn page_markdown(name: &str) -> String {
    format!("{name}.md")
}

/// The page name an internal href from [`page_href`] stands for, without its
/// fragment. `None` for any other URL.
pub(crate) fn href_page(href: &str) -> Option<&str> {
    let path = href.split('#').next().unwrap_or(href);
    path.strip_prefix(ROOT)
        .unwrap_or(path)
        .strip_suffix(".html")
}

/// The href of a file in another site: `up` folders out of this one, then
/// `path` from the output root.
pub(crate) fn other_site_href(up: usize, path: &str) -> String {
    if up == 0 {
        path.to_string()
    } else {
        format!("{ROOT}{}{path}", "../".repeat(up))
    }
}

/// How many folders below its site's output folder page `name` is written.
pub(crate) fn depth(name: &str) -> usize {
    name.matches('/').count()
}

/// Whether `name` forms a clean output path: segments of `[A-Za-z0-9_-]`
/// separated by single `/`s, none of them taking over the asset folder.
pub(crate) fn is_page_path(name: &str) -> bool {
    name.split('/').all(is_segment) && name.split('/').next() != Some("_wdoc")
}

/// Whether `s` forms one clean file or folder name.
pub(crate) fn is_segment(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `url` as written on a page `depth` folders down.
pub(crate) fn relative_url(url: &str, depth: usize) -> Cow<'_, str> {
    if let Some(rest) = url.strip_prefix(ROOT) {
        return Cow::Owned(format!("{}{rest}", "../".repeat(depth)));
    }
    if depth == 0 || !counts_from_site(url) {
        return Cow::Borrowed(url);
    }
    Cow::Owned(format!("{}{url}", "../".repeat(depth)))
}

/// Whether `url` is a relative path that counts from the site's folder: not
/// empty, a fragment, a query, rooted, page-relative, or with a scheme.
fn counts_from_site(url: &str) -> bool {
    !url.is_empty()
        && !url.starts_with(['#', '/', '?', '.', '&'])
        && !url
            .find(':')
            .is_some_and(|i| !url[..i].contains(['/', '#', '?']))
}

/// The attributes whose value is one URL.
const URL_ATTRS: &[&str] = &[
    "href",
    "src",
    "data-src",
    "poster",
    "action",
    "formaction",
    "data",
    "xlink:href",
];

/// Rewrite every URL in a finished page for a page `depth` folders down: the
/// URL attributes of every tag, `srcset`, and `url(…)` in `style` attributes
/// and `<style>` elements. Text, comments and script bodies are left alone.
pub(crate) fn relativize_html(html: &str, depth: usize) -> Cow<'_, str> {
    if depth == 0 && !html.contains(ROOT) {
        return Cow::Borrowed(html);
    }
    let mut out = String::with_capacity(html.len() + html.len() / 32);
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |i| i + 3);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let end = tag_end(rest);
        let tag = &rest[..end];
        rest = &rest[end..];
        relativize_tag(tag, depth, &mut out);
        // The body of these two is text to the HTML parser, up to its end tag.
        for (open, close) in [("<style", "</style"), ("<script", "</script")] {
            if starts_with_tag(tag, open) {
                let end = find_ignore_case(rest, close).unwrap_or(rest.len());
                if open == "<style" {
                    out.push_str(&relativize_css(&rest[..end], depth));
                } else {
                    out.push_str(&rest[..end]);
                }
                rest = &rest[end..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Rewrite every `url(…)` in a stylesheet for a file `depth` folders down.
pub(crate) fn relativize_css(css: &str, depth: usize) -> Cow<'_, str> {
    if !css.contains("url(") || (depth == 0 && !css.contains(ROOT)) {
        return Cow::Borrowed(css);
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("url(") {
        let start = at + "url(".len();
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let lead = rest.len() - rest.trim_start_matches([' ', '"', '\'']).len();
        // `&quot;` and `&#39;` are the quotes of a `style` attribute.
        let lead = ["&quot;", "&#39;"]
            .iter()
            .find(|q| rest[lead..].starts_with(**q))
            .map_or(lead, |q| lead + q.len());
        out.push_str(&rest[..lead]);
        rest = &rest[lead..];
        let end = rest.find(')').unwrap_or(rest.len());
        out.push_str(&relative_url(&rest[..end], depth));
        rest = &rest[end..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The byte length of the tag `s` starts with: up to the first `>` outside a
/// quoted attribute value.
fn tag_end(s: &str) -> usize {
    let mut quote = None;
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) if q == b => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return i + 1,
            _ => {}
        }
    }
    s.len()
}

/// Whether `tag` opens the element `open` (`<style` matches `<style>`, not
/// `<styled>`).
fn starts_with_tag(tag: &str, open: &str) -> bool {
    tag.get(..open.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(open))
        && tag[open.len()..].starts_with([' ', '>', '\n', '\t', '/'])
}

/// The first position of the ASCII `needle` in `s`, ignoring case.
fn find_ignore_case(s: &str, needle: &str) -> Option<usize> {
    s.as_bytes()
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Copy one tag into `out` with its URL attributes rewritten.
fn relativize_tag(tag: &str, depth: usize, out: &mut String) {
    let mut rest = tag;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq]
            .trim_end()
            .rsplit([' ', '\n', '\t', '"', '\'', '/'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let after = &rest[eq + 1..];
        let lead = after.len() - after.trim_start().len();
        let Some(quote) = after[lead..].chars().next().filter(|c| "\"'".contains(*c)) else {
            // An unquoted value: wdoc writes none, so it is an author's own
            // raw markup. Leave it as it was written.
            out.push_str(&rest[..eq + 1]);
            rest = after;
            continue;
        };
        let start = eq + 1 + lead + 1;
        let end = rest[start..].find(quote).map_or(rest.len(), |i| start + i);
        out.push_str(&rest[..start]);
        let value = &rest[start..end];
        if URL_ATTRS.contains(&name.as_str()) {
            out.push_str(&relative_url(value, depth));
        } else if name == "srcset" {
            let parts: Vec<String> = value
                .split(',')
                .map(|part| {
                    let part = part.trim();
                    relative_url(part, depth).into_owned()
                })
                .collect();
            out.push_str(&parts.join(", "));
        } else if name == "style" {
            out.push_str(&relativize_css(value, depth));
        } else {
            out.push_str(value);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_url_counts_from_the_site_folder() {
        for (url, want) in [
            ("a.html", "../a.html"),
            ("_wdoc/x.svg#i", "../_wdoc/x.svg#i"),
            ("~/a.html", "../a.html"),
            ("~/../index.html", "../../index.html"),
            ("a/b.html?q=x:y", "../a/b.html?q=x:y"),
            ("#top", "#top"),
            ("/abs", "/abs"),
            ("./near.png", "./near.png"),
            ("../up.html", "../up.html"),
            ("https://x/y", "https://x/y"),
            ("mailto:a@b", "mailto:a@b"),
            ("data:image/png;base64,AA", "data:image/png;base64,AA"),
            ("", ""),
        ] {
            assert_eq!(relative_url(url, 1), want, "{url}");
        }
        assert_eq!(relative_url("a.html", 0), "a.html");
        assert_eq!(relative_url("~/../index.html", 0), "../index.html");
    }

    #[test]
    fn a_page_is_rewritten_in_its_tags_and_styles_only() {
        let html = "<style>a{background:url('i.png')}</style>\
                    <!-- href=\"c\" --><a class=\"href=x\" href=\"p.html\" title='src=\"q\"'>src=\"t\"</a>\
                    <img srcset=\"a.png 1x, b.png 2x\" src=\"a.png\">\
                    <i style=\"background:url(&quot;z.png&quot;)\"></i>\
                    <script src=\"s.js\">var href=\"k\";if(a<b){}</script><use href=\"_wdoc/i.svg#a\"/>";
        assert_eq!(
            relativize_html(html, 2),
            "<style>a{background:url('../../i.png')}</style>\
             <!-- href=\"c\" --><a class=\"href=x\" href=\"../../p.html\" title='src=\"q\"'>src=\"t\"</a>\
             <img srcset=\"../../a.png 1x, ../../b.png 2x\" src=\"../../a.png\">\
             <i style=\"background:url(&quot;../../z.png&quot;)\"></i>\
             <script src=\"../../s.js\">var href=\"k\";if(a<b){}</script><use href=\"../../_wdoc/i.svg#a\"/>"
        );
        assert!(matches!(relativize_html(html, 0), Cow::Borrowed(_)));
    }

    #[test]
    fn page_paths() {
        for ok in ["a", "blog/first", "a/b/c-1_2"] {
            assert!(is_page_path(ok), "{ok}");
        }
        for bad in [
            "", "/a", "a/", "a//b", "../a", "a/../b", "a b", "_wdoc/x", "a.b",
        ] {
            assert!(!is_page_path(bad), "{bad}");
        }
        assert_eq!(href_page("blog/first.html#s"), Some("blog/first"));
    }
}
