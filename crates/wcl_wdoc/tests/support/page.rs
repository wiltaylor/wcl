//! Reading a built page back with its stylesheets.

use std::path::Path;

/// Read a built page with every stylesheet it links from `_wdoc/` put in place
/// of its link, so a test can look at markup and CSS as one text. The URLs in
/// the CSS then count from the page, as those of any `<style>` do.
pub fn read_page(path: impl AsRef<Path>) -> std::io::Result<String> {
    let path = path.as_ref();
    let mut html = std::fs::read_to_string(path)?;
    let mut from = 0;
    while let Some(at) = html[from..].find("<link rel=\"stylesheet\" href=\"") {
        let start = from + at;
        let end = start + html[start..].find('>').expect("link closes") + 1;
        let href = html[start..end].split('"').nth(3).expect("href");
        from = end;
        let Some((file, _)) = href.split_once("?v=") else {
            continue;
        };
        let (site, _) = file.split_once("_wdoc/").expect("a bundled stylesheet");
        let css = std::fs::read_to_string(path.with_file_name(file))?;
        let style = format!("<style>{}</style>", css.replace("../", site));
        html.replace_range(start..end, &style);
        from = start + style.len();
    }
    Ok(html)
}
