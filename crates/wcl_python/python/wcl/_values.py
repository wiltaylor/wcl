"""Classes for the WCL values that no Python type fits."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Literal


class Identifier(str):
    """A name used as data, such as the label of ``server web {}``."""

    __slots__ = ()

    def __repr__(self) -> str:
        return f"Identifier({super().__repr__()})"


class Symbol(str):
    """A symbol, such as ``:gold``. The text has no colon."""

    __slots__ = ()

    def __repr__(self) -> str:
        return f"Symbol({super().__repr__()})"


@dataclass(frozen=True, slots=True)
class Tensor:
    """A dense array of numbers."""

    shape: tuple[int, ...]
    """The extent of each dimension, outermost first."""
    data: list[Any]
    """The elements in row-major order."""


@dataclass(frozen=True, slots=True)
class Variant:
    """One variant of a union."""

    union: str
    """The full name of the union, for example ``company.Shape``."""
    name: str
    shape: Literal["unit", "positional", "record"]
    value: Any
    """``None`` for a unit variant, a ``dict`` for a record variant."""


@dataclass(frozen=True, slots=True)
class Function:
    """A function value. Python cannot call it."""

    name: str | None
    signature: str
    """The type, for example ``fn(i64) -> i64``."""
    source: str
    """The function as WCL source."""


@dataclass(frozen=True, slots=True)
class Reference:
    """A field that points at a block or a declaration instead of a value."""

    kind: str
    """What it points at, for example ``block`` or ``type``."""
    path: str
    """The path as the document writes it."""


@dataclass(frozen=True, slots=True)
class Declaration:
    """A ``type``, ``interface``, ``union`` or ``symbol_set``, or a part of one."""

    kind: str
    name: str
    source: str
    """The declaration as WCL source."""
