"""Opening, reading, checking and editing a document."""

import gc
import json
import threading
import time
from collections.abc import Callable
from pathlib import Path

import pytest

import wcl

REPO = Path(__file__).parents[3]

CONFIG = """\
@document type Config { @children("server") servers: list<Server>  title: utf8? }
@block("server") type Server {
  @inline(0) id: identifier
  host: utf8
  @default(8080) port: u16
}
title = "fleet"
server web { host = "a" }
server db { host = "b"  port = 5432 }
"""


# ── Reading ──────────────────────────────────────────────────────────────


def test_get() -> None:
    doc = wcl.Document.from_string(CONFIG, name="fleet.wcl")
    assert doc.name == "fleet.wcl" and doc.namespace == ""
    assert repr(doc) == "Document(\"fleet.wcl\")"
    assert doc.get("title") == "fleet"
    assert doc.get("servers.web.port") == 8080  # the schema default
    assert [s.get("port") for s in doc.get("servers")] == [8080, 5432]
    assert doc.get("servers.db").get("host") == "b"
    assert doc.get("nothing") is None
    assert doc.get("nothing.at.all", 7) == 7
    assert doc.get("servers.db").get("nothing", 7) == 7
    assert doc.get("", 7) == 7


def test_fields_and_blocks() -> None:
    doc = wcl.Document.from_string(CONFIG)
    assert [(f.name, f.value) for f in doc.fields()] == [("title", "fleet")]
    web, db = doc.blocks()
    assert (db.kind, db.labels) == ("server", ["db"])
    assert [(f.name, f.value) for f in db.fields()] == [("host", "b"), ("port", 5432)]
    assert web.blocks() == []


def test_to_dict() -> None:
    doc = wcl.Document.from_string(CONFIG)
    db = {
        "kind": "server",
        "labels": ["db"],
        "fields": {"host": "b", "port": 5432},
        "blocks": [],
        "tables": [],
    }
    assert doc.blocks()[1].to_dict() == db
    tree = doc.to_dict()
    assert tree["fields"] == {"title": "fleet"}
    assert tree["blocks"][1] == db
    assert tree["connections"] == []
    assert json.loads(json.dumps(tree)) == tree


def test_to_dict_has_connections_and_tables() -> None:
    connections = wcl.Document.from_file(REPO / "examples/connections.wcl").to_dict()
    assert {"source", "destination", "kind"} == set(connections["connections"][0])
    tables = wcl.Document.from_file(REPO / "examples/tables.wcl").to_dict()
    (table,) = tables["blocks"][0]["tables"]
    assert table["name"] == "users"
    assert table["rows"][0] == ["alice", 30, True]


def test_the_body_of_a_template_is_not_in_to_dict() -> None:
    source = """
@block("repeat") @contextual type Repeat { each: list<i64> }
repeat { each = [1, 2]  item { n = value } }
"""
    (repeat,) = wcl.Document.from_string(source).blocks()
    assert repeat.to_dict()["fields"] == {"each": [1, 2]}
    assert repeat.to_dict()["blocks"] == []
    assert [b.kind for b in repeat.blocks()] == ["item"]


def test_imports() -> None:
    doc = wcl.Document.from_file(REPO / "examples/imports/main.wcl")
    assert doc.namespace == "app"
    assert doc.get("shared.brand") == "wcl"  # shared.wcl
    assert doc.get("svc.region") == "us-east-1"  # web-defaults.wcl, inside the block
    assert doc.get("svc.port") == 9090
    source = (REPO / "examples/imports/main.wcl").read_text()
    doc = wcl.Document.from_string(source, base_dir=REPO / "examples/imports")
    assert doc.get("svc.tier") == "gold"


def test_a_failed_import_in_a_block_is_an_error() -> None:
    doc = wcl.Document.from_string('server web { import "./no.wcl"  port = 1 }')
    (block,) = doc.blocks()
    reads: list[Callable[[], object]] = [block.fields, block.blocks, block.to_dict, doc.to_dict]
    for read in reads:
        with pytest.raises(wcl.WclEvalError, match="no.wcl"):
            read()


# ── Lifetimes and threads ────────────────────────────────────────────────


def test_objects_outlive_the_document() -> None:
    doc = wcl.Document.from_string(CONFIG)
    block, field, listed = doc.blocks()[1], doc.fields()[0], doc.get("servers")[0]
    del doc
    gc.collect()
    assert block.get("port") == 5432 and field.value == "fleet" and listed.labels == ["web"]
    inner = block.fields()[1]
    del block
    gc.collect()
    assert inner.value == 5432


def on_threads(work: list[Callable[[], object]]) -> list[object]:
    """Run each call on a thread of its own, all from the same moment."""
    results: list[object] = [None] * len(work)
    barrier = threading.Barrier(len(work))

    def target(index: int) -> None:
        barrier.wait()
        results[index] = work[index]()

    threads = [
        threading.Thread(target=target, args=(i,), daemon=True) for i in range(len(work))
    ]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join(timeout=30)
        assert not thread.is_alive(), "the threads wait for each other"
    return results


def test_threads_read_one_document() -> None:
    path = REPO / "examples/connections.wcl"
    expected = wcl.Document.from_file(path).to_dict()
    for _ in range(50):
        doc = wcl.Document.from_file(path)
        trees = on_threads([doc.to_dict, lambda: len(doc.validate()), doc.to_dict, doc.to_dict])
        assert trees == [expected, 0, expected, expected]


def test_other_threads_run_while_rust_evaluates() -> None:
    step = "fn(acc: i64, x: i64) -> i64 { (acc + x) % 1000 }"
    source = f"@schemaless v = fold(range(0, 300000), 0, {step})"
    doc = wcl.Document.from_string(source)
    started, done = threading.Event(), threading.Event()

    def evaluate() -> None:
        started.set()
        doc.get("v")
        done.set()

    thread = threading.Thread(target=evaluate)
    thread.start()
    started.wait()
    turns = 0
    while not done.is_set():
        time.sleep(0.001)
        turns += 1
    thread.join()
    assert turns > 10


# ── Errors ───────────────────────────────────────────────────────────────


def test_syntax_error() -> None:
    with pytest.raises(wcl.WclSyntaxError) as caught:
        wcl.Document.from_string("a = 1\nb = \u00e9\u00e9 = )\nc = (\n", name="bad.wcl")
    error = caught.value
    assert isinstance(error, wcl.WclError)
    assert (error.file, error.line, error.code) == ("bad.wcl", 2, "wcl::parse")
    assert error.column is not None
    assert str(error) == f"bad.wcl:2:{error.column}: {error.message}"
    assert error.others and all(isinstance(e, wcl.WclSyntaxError) for e in error.others)


def test_columns_count_characters() -> None:
    source = '@schemaless a = "\u00e9\u00e9\u00e9" + )'
    with pytest.raises(wcl.WclSyntaxError) as caught:
        wcl.Document.from_string(source)
    assert (caught.value.line, caught.value.column) == (1, source.index(")") + 1)


def test_syntax_error_in_an_import(tmp_path: Path) -> None:
    (tmp_path / "part.wcl").write_text("a = 1\nb = \n")
    (tmp_path / "main.wcl").write_text('import "./part.wcl"\n')
    with pytest.raises(wcl.WclSyntaxError) as caught:
        wcl.Document.from_file(tmp_path / "main.wcl")
    assert caught.value.file is not None and caught.value.file.endswith("part.wcl")


def test_files_that_do_not_read(tmp_path: Path) -> None:
    missing = tmp_path / "no.wcl"
    with pytest.raises(FileNotFoundError) as caught:
        wcl.Document.from_file(missing)
    assert caught.value.filename == str(missing)
    assert str(caught.value) == f"[Errno 2] No such file or directory: '{missing}'"
    broken = tmp_path / "bytes.wcl"
    broken.write_bytes(b"a = \xff")
    with pytest.raises(wcl.WclSyntaxError) as syntax:
        wcl.Document.from_file(str(broken))
    assert syntax.value.file == str(broken)


def test_evaluation_error() -> None:
    doc = wcl.Document.from_string("@schemaless a = 1\n@schemaless b = a / 0\n", name="x.wcl")
    assert doc.get("a") == 1
    for _ in range(2):
        with pytest.raises(wcl.WclEvalError) as caught:
            doc.get("b")
        assert (caught.value.file, caught.value.line) == ("x.wcl", 2)
        assert caught.value.code == "wcl::eval::arithmetic"
    with pytest.raises(wcl.WclEvalError):
        doc.to_dict()
    assert [f.name for f in doc.fields()] == ["a", "b"]


def test_schema_errors() -> None:
    assert wcl.Document.from_string(CONFIG).validate() == []
    config = CONFIG.replace('"server") type', '"server", required_fields = ["host"]) type')
    source = config + 'server bad { hots = "c" }\n'
    errors = wcl.Document.from_string(source, name="fleet.wcl").validate()
    assert {e.kind for e in errors if isinstance(e, wcl.WclSchemaError)} == {
        "MissingRequired",
        "UnknownField",
    }
    assert all((e.file, e.line) == ("fleet.wcl", 10) for e in errors)
    # Reading a field that the schema does not have raises the same class.
    with pytest.raises(wcl.WclSchemaError) as caught:
        wcl.Document.from_string(source).blocks()[2].fields()[0].value
    assert caught.value.kind == "UnknownField"


def test_a_panic_is_an_ordinary_exception() -> None:
    from wcl import _wcl

    with pytest.raises(wcl.WclInternalError, match="on purpose") as caught:
        _wcl._panic()
    assert isinstance(caught.value, Exception)


def test_deep_nesting_does_not_end_the_process() -> None:
    with pytest.raises(wcl.WclError):
        wcl.Document.from_string("a = " + "(" * 100_000)
    recursive = "fn f(x: i64) -> i64 f(x + 1)\n@schemaless v = f(0)\n"
    results: list[BaseException] = []

    def read() -> None:
        try:
            wcl.Document.from_string(recursive).get("v")
        except Exception as error:
            results.append(error)

    on_threads([read, read])
    assert [type(e) for e in results] == [wcl.WclEvalError] * 2


# ── Editing ──────────────────────────────────────────────────────────────

COMMENTED = """\
// The fleet.
server web {
    port = 80 // public
    // Behind the proxy.
    host   =   "a"
}
"""


def test_set_field_keeps_comments() -> None:
    edited = wcl.set_field(COMMENTED, "server.port", "8080")
    assert edited == """\
// The fleet.
server web {
  port = 8080  // public
  // Behind the proxy.
  host = "a"
}
"""
    assert wcl.Document.from_string(edited).blocks()[0].get("port") == 8080


def test_format_source() -> None:
    formatted = wcl.format_source(COMMENTED)
    assert "// The fleet." in formatted and "port = 80  // public" in formatted
    assert wcl.format_source(formatted) == formatted
    with pytest.raises(wcl.WclSyntaxError) as caught:
        wcl.format_source("a = ", name="b.wcl")
    assert caught.value.file == "b.wcl"


def test_set_field_errors() -> None:
    with pytest.raises(wcl.WclEditError) as caught:
        wcl.set_field("@schemaless port = 1", "prot", "2")
    assert caught.value.help == "did you mean `port`?"
    with pytest.raises(wcl.WclEditError, match="not a field"):
        wcl.set_field(COMMENTED, "server", "2")
    with pytest.raises(wcl.WclSyntaxError):
        wcl.set_field(COMMENTED, "server.port", "2 +")


def test_set_field_in_a_source_with_imports() -> None:
    folder = REPO / "examples/imports"
    source = (folder / "main.wcl").read_text()
    edited = wcl.set_field(source, "svc.port", "1234", base_dir=folder)
    assert "port = 1234" in edited and 'import "./web-defaults.wcl"' in edited
    with pytest.raises(wcl.WclEditError) as caught:
        wcl.set_field(source, "svc.region", '"eu"', base_dir=folder)
    assert caught.value.file is not None and caught.value.file.endswith("web-defaults.wcl")
