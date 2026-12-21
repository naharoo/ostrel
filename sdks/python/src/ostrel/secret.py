"""The one rule for a value that must never be printed."""

from __future__ import annotations


class Redacted:
    """A base for what holds a secret: `str`, `repr`, `%r`, containers and tracebacks all show
    `Name(<redacted>)`, whatever fields the subclass has."""

    __slots__ = ()

    def __repr__(self) -> str:
        return f"{type(self).__name__}(<redacted>)"

    def __str__(self) -> str:
        return repr(self)
