"""The exceptions. The Rust half of the package raises them."""

from __future__ import annotations


class WclError(Exception):
    """Base class of every error that WCL reports.

    ``line`` and ``column`` count from 1, and ``column`` counts characters.
    An attribute is ``None`` when WCL does not know it.
    """

    message: str
    """What went wrong, without the position."""
    file: str | None
    """The file, or the name that the source was opened under."""
    line: int | None
    column: int | None
    code: str | None
    """The machine-readable code, for example ``wcl::eval::cycle``."""
    help: str | None
    """Advice on how to repair it."""

    def __init__(
        self,
        message: str,
        *,
        file: str | None = None,
        line: int | None = None,
        column: int | None = None,
        code: str | None = None,
        help: str | None = None,
    ) -> None:
        super().__init__(message)
        self.message = message
        self.file = file
        self.line = line
        self.column = column
        self.code = code
        self.help = help

    def __str__(self) -> str:
        place = [str(p) for p in (self.file, self.line, self.column) if p is not None]
        return ": ".join([*([":".join(place)] if place else []), self.message])


class WclSyntaxError(WclError):
    """The source is not valid WCL, or an import of it does not load."""

    others: tuple[WclSyntaxError, ...] = ()
    """The errors that the same parse found after this one."""


class WclEvalError(WclError):
    """A value does not evaluate."""


class WclSchemaError(WclError):
    """The document breaks its own schema."""

    kind: str | None = None
    """The kind of violation, for example ``MissingRequired``."""


class WclEditError(WclError):
    """A field cannot be changed: it does not exist, or it is in another file."""


class WclConversionError(WclError):
    """A WCL value has no Python form."""


class WclInternalError(WclError):
    """The Rust library panicked. This is a bug in WCL."""
