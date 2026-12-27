"""Uses the whole public API. `test_types.py` checks it with mypy and runs it."""

from pathlib import Path
from typing import Any, assert_type

import wcl

SOURCE = "@schemaless port = 80\nserver web {}\n"


def main() -> None:
    doc = wcl.Document.from_string(SOURCE, name="a.wcl", base_dir=Path("."))
    assert_type(doc.name, str)
    assert_type(doc.namespace, str)
    assert_type(doc.get("port"), Any)
    assert_type(doc.fields(), list[wcl.Field])
    assert_type(doc.blocks(), list[wcl.Block])
    assert_type(doc.validate(), list[wcl.WclError])
    assert_type(doc.to_dict(), dict[str, Any])
    block = doc.blocks()[0]
    assert_type(block.kind, str)
    assert_type(block.labels, list[Any])
    assert_type(block.to_dict(), dict[str, Any])
    assert_type(doc.fields()[0].name, str)
    assert_type(doc.fields()[0].value, Any)
    assert_type(wcl.format_source(SOURCE), str)
    assert_type(wcl.set_field(SOURCE, "port", "81"), str)
    try:
        wcl.Document.from_string("a = ")
    except wcl.WclSyntaxError as error:
        assert_type(error.line, int | None)
        assert_type(error.others, tuple[wcl.WclSyntaxError, ...])


main()
