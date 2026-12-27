"""Which Python value each kind of WCL value becomes."""

from typing import Any

import pytest

import wcl


def read(expression: str, declarations: str = "") -> Any:
    source = f"{declarations}\n@schemaless v = {expression}\n"
    return wcl.Document.from_string(source).get("v")


@pytest.mark.parametrize(
    "kind", ["i8", "i16", "i32", "i64", "isize", "u8", "u16", "u32", "u64", "usize"]
)
def test_integers(kind: str) -> None:
    value = read(f"100{kind}")
    assert value == 100 and type(value) is int


@pytest.mark.parametrize(
    ("expression", "expected"),
    [
        ("170141183460469231731687303715884105727i128", 2**127 - 1),
        ("-170141183460469231731687303715884105727i128", -(2**127) + 1),
        ("340282366920938463463374607431768211455u128", 2**128 - 1),
        ("18446744073709551615u64", 2**64 - 1),
        ("-9223372036854775807i64", -(2**63) + 1),
    ],
)
def test_wide_integers_are_exact(expression: str, expected: int) -> None:
    assert read(expression) == expected


def test_bool_none_and_floats() -> None:
    assert read("true") is True
    assert read("none") is None
    assert read("0.1") == 0.1
    # The nearest 32-bit float, widened without a change.
    assert read("0.1f32") == 0.10000000149011612


@pytest.mark.parametrize(
    ("expression", "expected"),
    [
        ('"h\u00e9 \U0001f600"', "h\u00e9 \U0001f600"),
        ('ascii"abc"', "abc"),
        ('utf16"h\u00e9 \U0001f600"', "h\u00e9 \U0001f600"),
        ('utf32"h\u00e9 \U0001f600"', "h\u00e9 \U0001f600"),
    ],
)
def test_strings(expression: str, expected: str) -> None:
    value = read(expression)
    assert value == expected and type(value) is str


def test_symbols_and_identifiers_are_marked_strings() -> None:
    symbol = read(":gold")
    assert symbol == "gold" and type(symbol) is wcl.Symbol
    assert repr(symbol) == "Symbol('gold')"
    (label,) = wcl.Document.from_string("server web {}").blocks()[0].labels
    assert label == "web" and type(label) is wcl.Identifier
    assert repr(label) == "Identifier('web')"


def test_lists_and_records_are_plain() -> None:
    value = read('[{ name: "a", n: 1 }, { name: "b", n: 2 }]')
    assert value == [{"name": "a", "n": 1}, {"name": "b", "n": 2}]
    assert type(value) is list and type(value[0]) is dict


def test_tensor() -> None:
    value = read("tensor([1, 2, 3, 4, 5, 6], [2, 3])")
    assert value == wcl.Tensor((2, 3), [1, 2, 3, 4, 5, 6])


SHAPE = "union Shape { Dot none  Size i64  Circle { radius: f64 } }"


def test_variants() -> None:
    assert read("Shape::Dot", SHAPE) == wcl.Variant("Shape", "Dot", "unit", None)
    assert read("Shape::Size(3)", SHAPE) == wcl.Variant("Shape", "Size", "positional", 3)
    circle = wcl.Variant("Shape", "Circle", "record", {"radius": 1.5})
    assert read("Shape::Circle { radius: 1.5 }", SHAPE) == circle


def test_function() -> None:
    value = read("fn(x: i64) -> i64 x * 2")
    assert isinstance(value, wcl.Function)
    assert value.signature == "fn(i64) -> i64"
    assert "x * 2" in value.source


REFERENCES = """
@document type Config { @children("server") servers: list<Server>  main: &Server }
@block("server") type Server { @inline(0) id: identifier  port: u16 }
server web { port = 80 }
main = servers.web
"""


def test_reference_and_declaration() -> None:
    doc = wcl.Document.from_string(REFERENCES)
    main = doc.get("main")
    assert main == wcl.Reference("block", "servers.web")
    assert doc.get(main.path).labels == ["web"]
    # A path steps through the reference.
    assert doc.get("main.port") == 80
    declaration = doc.get("Server")
    assert isinstance(declaration, wcl.Declaration)
    assert (declaration.kind, declaration.name) == ("type", "Server")
    assert "port: u16" in declaration.source


def test_a_unit_without_a_type_is_an_error() -> None:
    with pytest.raises(wcl.WclEvalError) as caught:
        read("5MiB")
    assert caught.value.code == "wcl::eval::unit_without_type"


def test_a_value_that_nests_too_deep_is_an_error() -> None:
    union = "union Tree { Leaf none  Node { child: Tree } }"
    step = "fn(acc: Tree, x: i64) -> Tree Tree::Node { child: acc }"
    assert read(f"fold(range(0, 3), Tree::Leaf, {step})", union).name == "Node"
    with pytest.raises(wcl.WclConversionError, match="500 levels"):
        read(f"fold(range(0, 600), Tree::Leaf, {step})", union)
