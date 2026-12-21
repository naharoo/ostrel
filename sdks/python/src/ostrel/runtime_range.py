"""The range of runtime versions a generated stub declares, and the check of the runtime."""

from __future__ import annotations

import enum
from dataclasses import dataclass

from ostrel._version import SDK_VERSION

_U64_MAX = 2**64 - 1
_DIGITS = frozenset("0123456789")
_PRE_RELEASE_CHARACTERS = frozenset(
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-"
)


class Admission(enum.Enum):
    """What a range says of a runtime version."""

    ADMITTED = "admitted"
    OUTSIDE = "outside"
    MALFORMED_RANGE = "malformed_range"
    MALFORMED_RUNTIME = "malformed_runtime"


class IncompatibleRuntimeError(Exception):
    """A generated stub needs another runtime than the one that is imported."""

    def __init__(self, message: str, required: str, runtime: str) -> None:
        super().__init__(message)
        self.required = required
        self.runtime = runtime


@dataclass(frozen=True)
class _Version:
    major: int
    minor: int
    patch: int
    pre_release: tuple[str, ...] | None

    def at_least(self, bound: _Version) -> bool:
        own, lowest = (self.major, self.minor, self.patch), (bound.major, bound.minor, bound.patch)
        if own != lowest:
            return own > lowest
        if self.pre_release is None or bound.pre_release is None:
            return self.pre_release is None or bound.pre_release is not None
        return _compare_pre_releases(self.pre_release, bound.pre_release) >= 0

    def is_of_release(self, other: _Version) -> bool:
        return (self.major, self.minor, self.patch) == (other.major, other.minor, other.patch)

    def end_of_caret_range(self) -> _Version:
        if self.major > 0:
            return _Version(self.major + 1, 0, 0, None)
        if self.minor > 0:
            return _Version(0, self.minor + 1, 0, None)
        return _Version(0, 0, self.patch + 1, None)

    def in_range_from(self, lower: _Version) -> bool:
        if self.pre_release is not None and not (
            lower.pre_release is not None and self.is_of_release(lower)
        ):
            return False
        return self.at_least(lower) and not self.at_least(lower.end_of_caret_range())


def _compare_identifiers(left: str, right: str) -> int:
    left_numeric, right_numeric = (
        left.isascii() and left.isdigit(),
        right.isascii() and right.isdigit(),
    )
    if left_numeric and right_numeric:
        return _sign((len(left), left), (len(right), right))
    if left_numeric != right_numeric:
        return -1 if left_numeric else 1
    return _sign(left.encode(), right.encode())


def _compare_pre_releases(left: tuple[str, ...], right: tuple[str, ...]) -> int:
    for own, other in zip(left, right, strict=False):
        order = _compare_identifiers(own, other)
        if order != 0:
            return order
    return _sign(len(left), len(right))


def _sign(left: object, right: object) -> int:
    return (left > right) - (left < right)  # type: ignore[operator,no-any-return]


def _number(text: str) -> tuple[int, str] | None:
    end = 0
    while end < len(text) and text[end] in _DIGITS:
        end += 1
    if end == 0 or int(text[:end]) > _U64_MAX:
        return None
    return int(text[:end]), text[end:]


def _is_pre_release(text: str) -> bool:
    identifiers = text.split(".")
    return all(
        identifier != "" and set(identifier) <= _PRE_RELEASE_CHARACTERS
        for identifier in identifiers
    )


def _version(text: str, *, build_allowed: bool) -> _Version | None:
    parts: list[int] = []
    rest = text
    for _ in range(2):
        found = _number(rest)
        if found is None or not found[1].startswith("."):
            return None
        parts.append(found[0])
        rest = found[1][1:]
    found = _number(rest)
    if found is None:
        return None
    parts.append(found[0])
    rest = found[1]
    pre_release: tuple[str, ...] | None = None
    if rest.startswith("-"):
        pre, plus, tail = rest[1:].partition("+")
        if not _is_pre_release(pre):
            return None
        pre_release = tuple(pre.split("."))
        rest = plus + tail
    if rest and not (rest.startswith("+") and build_allowed):
        return None
    return _Version(parts[0], parts[1], parts[2], pre_release)


def admission(required: str, runtime: str) -> Admission:
    """What the range `required` (``^MAJOR.MINOR.PATCH[-PRE]``) says of the version `runtime`."""
    if not required.startswith("^"):
        return Admission.MALFORMED_RANGE
    lower = _version(required[1:], build_allowed=False)
    if lower is None:
        return Admission.MALFORMED_RANGE
    linked = _version(runtime, build_allowed=True)
    if linked is None:
        return Admission.MALFORMED_RUNTIME
    return Admission.ADMITTED if linked.in_range_from(lower) else Admission.OUTSIDE


_REFUSALS = {
    Admission.OUTSIDE: "the generated code needs another version of ostrel than the one imported",
    Admission.MALFORMED_RANGE: (
        "the generated code declares no runtime range of the form ^MAJOR.MINOR.PATCH[-PRE]"
    ),
    Admission.MALFORMED_RUNTIME: "the imported ostrel has no version",
}


def require_runtime(required: str) -> None:
    """Returns when the runtime is in the range `required`; raises `IncompatibleRuntimeError`."""
    verdict = admission(required, SDK_VERSION)
    if verdict is not Admission.ADMITTED:
        raise IncompatibleRuntimeError(_REFUSALS[verdict], required, SDK_VERSION)
