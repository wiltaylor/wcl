"""Read, check and edit WCL files.

``Document`` opens a file or a string and evaluates it. ``set_field`` and
``format_source`` return new source text. Every failure of WCL itself is a
``WclError``; a file that cannot be read is an ``OSError``.
"""

from ._errors import (
    WclConversionError,
    WclEditError,
    WclError,
    WclEvalError,
    WclInternalError,
    WclSchemaError,
    WclSyntaxError,
)
from ._values import Declaration, Function, Identifier, Reference, Symbol, Tensor, Variant
from ._wcl import Block, Document, Field, format_source, set_field

__all__ = [
    "Block",
    "Declaration",
    "Document",
    "Field",
    "Function",
    "Identifier",
    "Reference",
    "Symbol",
    "Tensor",
    "Variant",
    "WclConversionError",
    "WclEditError",
    "WclError",
    "WclEvalError",
    "WclInternalError",
    "WclSchemaError",
    "WclSyntaxError",
    "format_source",
    "set_field",
]
