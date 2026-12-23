//! The files a site writes beside its pages: its `output` blocks.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use wcl_lang::{Document, Value, VariantPayload};

use super::assets::{asset_destination, create_parent};
use super::check::BuildError;
use super::sites::SiteSpec;
use crate::kits::site_outputs;
use crate::render::{escape_html, label_string, map_utf8, record_lower_error};

/// Write every `output` of the site into `out_dir`. `site` is the `SiteCtx`
/// each `render` gets, and `taken` holds the files the pages wrote.
pub(super) fn write_outputs(
    doc: &Document,
    spec: &SiteSpec<'_>,
    out_dir: &Path,
    site: &Value,
    mut taken: HashSet<String>,
) -> Result<(), BuildError> {
    let Some(block) = &spec.block else {
        return Ok(());
    };
    for output in site_outputs(block) {
        let path = label_string(&output).unwrap_or_default();
        let fail = |why: &str| BuildError::BadPage(format!("output \"{path}\": {why}"));
        if !is_output_path(&path) {
            return Err(fail(
                "the path is one or more names of letters, digits, `.`, `_` and `-` with `/` \
                 between them, and may not start with `_wdoc/`",
            ));
        }
        if !taken.insert(path.clone()) {
            return Err(fail("the site already writes a file there"));
        }
        let Some(Ok(Value::Function(render))) = output.field("render").map(|f| f.value()) else {
            continue;
        };
        let value = match doc.call_value(render, std::slice::from_ref(site)) {
            Ok(value) => value,
            Err(err) => {
                record_lower_error(&output, err);
                continue;
            }
        };
        let text = output_text(&path, &value).map_err(|why| fail(&why))?;
        let dest = asset_destination(out_dir, Path::new(&path))
            .map_err(|e| BuildError::Io(e, format!("output {path}")))?;
        create_parent(&dest)?;
        fs::write(&dest, text)
            .map_err(|e| BuildError::Io(e, format!("write {}", dest.display())))?;
    }
    Ok(())
}

/// Whether `path` names a file below the site's folder, outside `_wdoc/`.
fn is_output_path(path: &str) -> bool {
    !path.starts_with("_wdoc/")
        && path.split('/').all(|name| {
            !matches!(name, "" | "." | "..")
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
}

/// What an output's `render` returned, as the text of its file.
fn output_text(path: &str, value: &Value) -> Result<String, String> {
    if let Value::Utf8(text) | Value::Ascii(text) = value {
        return Ok(text.clone());
    }
    if path.ends_with(".json") {
        return serde_json::to_string_pretty(value)
            .map(|json| json + "\n")
            .map_err(|e| e.to_string());
    }
    if let Value::List(items) = value
        && let Some(union) = items.iter().find_map(|item| match item {
            Value::Variant { union, .. } => union.last(),
            _ => None,
        })
    {
        return match union.as_str() {
            "Xml" => xml_text(items),
            "Html" => Err("a `list<Html>` is a page; write a `page` with a `template`".to_string()),
            other => Err(format!(
                "a `list<{other}>` is not something an output writes"
            )),
        };
    }
    Err(format!(
        "`render` returned a value of type {}; return `utf8` or a `list<Xml>`, or end the path \
         in `.json` to write the value as JSON",
        value.type_name()
    ))
}

/// The XML document whose nodes are `items`.
fn xml_text(items: &[Value]) -> Result<String, String> {
    let mut roots = 0;
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    for item in items {
        roots +=
            usize::from(matches!(item, Value::Variant { variant, .. } if variant == "Element"));
        write_xml(item, &mut out)?;
    }
    if roots != 1 {
        return Err(format!(
            "an XML document has one element at the top, not {roots}"
        ));
    }
    out.push('\n');
    Ok(out)
}

/// Append one `Xml` node to `out`.
fn write_xml(node: &Value, out: &mut String) -> Result<(), String> {
    let Value::Variant {
        variant,
        payload: VariantPayload::Record(map),
        ..
    } = node
    else {
        return Ok(());
    };
    if variant == "Text" {
        out.push_str(&xml_escape(&map_utf8(map, "value").unwrap_or_default()));
        return Ok(());
    }
    let tag = map_utf8(map, "tag").unwrap_or_default();
    if !is_xml_name(&tag) {
        return Err(format!("`{tag}` is not the name of an XML element"));
    }
    out.push('<');
    out.push_str(&tag);
    if let Some(Value::List(attrs)) = map.get("attrs") {
        for attr in attrs.iter() {
            let Value::List(pair) = attr else { continue };
            let [Value::Utf8(name), Value::Utf8(value)] = pair.as_slice() else {
                continue;
            };
            if !is_xml_name(name) {
                return Err(format!("`{name}` is not the name of an XML attribute"));
            }
            out.push_str(&format!(" {name}=\"{}\"", xml_escape(value)));
        }
    }
    match map.get("children") {
        Some(Value::List(children)) if !children.is_empty() => {
            out.push('>');
            for child in children.iter() {
                write_xml(child, out)?;
            }
            out.push_str(&format!("</{tag}>"));
        }
        _ => out.push_str("/>"),
    }
    Ok(())
}

/// Whether `name` is an XML name, of ASCII characters and one prefix at most.
fn is_xml_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split(':').collect();
    parts.len() <= 2
        && parts.iter().all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
}

/// `text` for an element or an attribute, without the control characters that
/// XML has no way to write.
fn xml_escape(text: &str) -> String {
    let legal: String = text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect();
    escape_html(&legal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_paths() {
        for good in ["feed.xml", "api/v1/pages.json", ".nojekyll", "CNAME"] {
            assert!(is_output_path(good), "{good}");
        }
        for bad in [
            "",
            "/a",
            "a/",
            "../a",
            "a/../b",
            "_wdoc/x.css",
            "a b",
            "a\\b",
        ] {
            assert!(!is_output_path(bad), "{bad}");
        }
    }

    #[test]
    fn xml_names_and_text() {
        for good in ["a", "atom:link", "_x", "a-b.c"] {
            assert!(is_xml_name(good), "{good}");
        }
        for bad in ["", "1a", "a b", "a:b:c", ":a", "a>"] {
            assert!(!is_xml_name(bad), "{bad}");
        }
        assert_eq!(xml_escape("a<b&\"c\"\u{1}\n"), "a&lt;b&amp;&quot;c&quot;\n");
    }
}
