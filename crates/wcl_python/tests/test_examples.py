"""Python reads from `examples/` the same values as Rust does.

`WCL_RUST_VALUES` names the output of the Rust program `dump_values`
(`crates/wcl_lang/examples/`). `just python-test` sets it.
"""

import json
import os
import struct
from pathlib import Path
from typing import Any

import pytest

import wcl

REPO = Path(__file__).parents[3]
RUST: dict[str, Any] = json.loads(Path(os.environ["WCL_RUST_VALUES"]).read_text())


def tagged(value: Any) -> Any:
    """A Python value in the form that `dump_values` prints."""
    match value:
        case None:
            return ["None", None]
        case bool():
            return ["Bool", value]
        case int():
            return ["int", str(value)]
        case float():
            return ["float", struct.pack(">d", value).hex()]
        case wcl.Identifier() | wcl.Symbol():
            return [type(value).__name__, str(value)]
        case str():
            return ["str", value]
        case list():
            return ["list", [tagged(v) for v in value]]
        case dict():
            return ["dict", {k: tagged(v) for k, v in value.items()}]
        case wcl.Function():
            return ["Function", [value.name, value.signature, value.source]]
        case wcl.Tensor():
            return ["Tensor", [list(value.shape), [tagged(v) for v in value.data]]]
        case wcl.Variant():
            return ["Variant", [value.union, value.name, value.shape, tagged(value.value)]]
        case wcl.Reference():
            return ["Reference", [value.kind, value.path]]
    raise AssertionError(f"unexpected {value!r}")


def python_tree(node: dict[str, Any]) -> dict[str, Any]:
    out = {
        "fields": {k: tagged(v) for k, v in node["fields"].items()},
        "blocks": [python_tree(b) for b in node["blocks"]],
    }
    if "kind" in node:
        out["kind"] = node["kind"]
        out["labels"] = [tagged(v) for v in node["labels"]]
        out["tables"] = [
            {"name": t["name"], "rows": [[tagged(v) for v in row] for row in t["rows"]]}
            for t in node["tables"]
        ]
    return out


def rust_tree(node: dict[str, Any]) -> dict[str, Any]:
    fields: dict[str, Any] = {}
    for name, value in node["fields"]:
        fields.setdefault(name, value)
    return {**node, "fields": fields, "blocks": [rust_tree(b) for b in node["blocks"]]}


def test_the_corpus_is_whole() -> None:
    files = {str(p.relative_to(REPO)) for p in REPO.glob("examples/**/*.wcl")}
    assert set(RUST) == files
    # Files that import `<wdoc.wcl>` do not open without wdoc. Most of the
    # others must evaluate, or the comparison compares nothing.
    assert sum("error" not in tree for tree in RUST.values()) >= 25


@pytest.mark.parametrize("name", sorted(RUST))
def test_same_values_as_rust(name: str, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(REPO)
    if "error" in RUST[name]:
        with pytest.raises(wcl.WclError) as caught:
            wcl.Document.from_file(name).to_dict()
        assert caught.value.message == RUST[name]["error"]
    else:
        tree = wcl.Document.from_file(name).to_dict()
        assert python_tree(tree) == rust_tree(RUST[name])
