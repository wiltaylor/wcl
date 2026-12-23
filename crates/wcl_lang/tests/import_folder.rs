//! `import "./posts/*.wcl"`: one import line for a folder of files.

use std::fs;
use std::path::Path;

use tempfile::TempDir;
use wcl_lang::Document;

/// A folder holding `files`, each `(path, source)`.
fn folder(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().unwrap();
    for (path, source) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    dir
}

const DOC: &str = "@document type D { @children(\"note\") notes: list<Note>  out: list<utf8> }\n\
                   @block(\"note\") type Note { @inline(0) name: utf8 }\n";

/// The names of every `note` the document gathers, in document order.
fn notes(dir: &Path) -> Vec<String> {
    let doc = Document::from_file(&dir.join("main.wcl")).unwrap_or_else(|e| panic!("{e}"));
    doc.blocks()
        .map(|b| {
            b.labels().unwrap()[0]
                .to_string()
                .trim_matches('"')
                .to_string()
        })
        .collect()
}

#[test]
fn a_star_imports_every_file_of_the_folder_in_path_order() {
    let main = format!("import \"./notes/*.wcl\"\n{DOC}");
    let dir = folder(&[
        ("main.wcl", &main),
        ("notes/b.wcl", "note \"b\" {}"),
        ("notes/a.wcl", "note \"a\" {}"),
        ("notes/.hidden.wcl", "note \"hidden\" {}"),
        ("notes/other.txt", "not wcl"),
        ("notes/deep/c.wcl", "note \"c\" {}"),
    ]);
    assert_eq!(notes(dir.path()), ["a", "b"]);
}

#[test]
fn two_stars_go_into_the_folders_below() {
    let main = format!("import \"./notes/**/*.wcl\"\n{DOC}");
    let dir = folder(&[
        ("main.wcl", &main),
        ("notes/z.wcl", "note \"z\" {}"),
        ("notes/deep/er/c.wcl", "note \"c\" {}"),
    ]);
    assert_eq!(notes(dir.path()), ["c", "z"]);
}

#[test]
fn a_file_is_left_out_of_its_own_pattern() {
    let main = format!("import \"*.wcl\"\n{DOC}");
    let dir = folder(&[("main.wcl", &main), ("a.wcl", "note \"a\" {}")]);
    assert_eq!(notes(dir.path()), ["a"]);
}

#[test]
fn a_pattern_that_matches_nothing_is_an_error() {
    let dir = folder(&[
        (
            "main.wcl",
            "import \"./notes/*.wlc\"\n@document type D { x: i64 }\nx = 1",
        ),
        ("notes/a.wcl", ""),
    ]);
    let opened = Document::from_file(&dir.path().join("main.wcl"));
    let err = opened.err().unwrap().to_string();
    assert!(err.contains("matches it"), "{err}");
}

#[test]
fn a_block_cannot_import_a_pattern() {
    let dir = folder(&[
        (
            "main.wcl",
            "@document type D { @child(\"b\") b: B? }\n@block(\"b\") @schemaless type B {}\nb { import \"./n/*.wcl\" }",
        ),
        ("n/a.wcl", "x = 1"),
    ]);
    let doc = Document::from_file(&dir.path().join("main.wcl")).unwrap();
    let errors = doc.schema_errors();
    let text = format!("{errors:?}");
    assert!(text.contains("top level of a file"), "{text}");
}

#[test]
fn an_interface_gathers_blocks_at_the_document_root() {
    let dir = folder(&[(
        "main.wcl",
        "interface Animal {}\n\
         @document type D { @children(Animal) animals: list<Animal> }\n\
         @block(\"dog\") type Dog extends Animal { @inline(0) name: utf8 }\n\
         @block(\"cat\") type Cat extends Animal { @inline(0) name: utf8 }\n\
         @block(\"tree\") type Tree { @inline(0) name: utf8 }\n\
         dog \"rex\" {}\ncat \"tom\" {}\n",
    )]);
    let path = dir.path().join("main.wcl");
    let doc = Document::from_file(&path).unwrap();
    assert_eq!(doc.schema_errors().len(), 0, "{:?}", doc.schema_errors());
    let animals = doc.get("animals").unwrap();
    assert_eq!(animals.as_block_list().map(|l| l.len()), Some(2));
    fs::write(
        &path,
        format!("{}tree \"oak\" {{}}\n", fs::read_to_string(&path).unwrap()),
    )
    .unwrap();
    let errors = format!("{:?}", Document::from_file(&path).unwrap().schema_errors());
    assert!(errors.contains("'tree' is not allowed"), "{errors}");
}
