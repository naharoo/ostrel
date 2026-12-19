"""The identifiers a Session names: the registrations a node holds and the attempts it claims."""

from __future__ import annotations

from dataclasses import dataclass

from ostrel.call import CallIdError, IdError, call_id, group_fault, prefixed_id


class RegIdError(IdError):
    """Text that is no registration id."""


class AttemptRefError(ValueError):
    """Text that names no attempt: its message is the text the frame named it by."""


def reg_id(text: str) -> str:
    """`text` if it is a registration id: `r_` and a lowercase, hyphenated UUID of version 7."""
    return prefixed_id(text, "r_", RegIdError)


@dataclass(frozen=True)
class AttemptRef:
    """One attempt of a call, or of one branch of a broadcast."""

    call_id: str
    branch: str
    attempt: int

    def order(self) -> tuple[str, str, int]:
        """The key attempts are listed by, so that a frame never depends on a hash."""
        return (self.call_id, self.branch, self.attempt)

    def __str__(self) -> str:
        return f"{self.call_id}/{self.branch}/{self.attempt}"


def attempt_ref(call: str, branch: str, attempt: int) -> AttemptRef:
    """The attempt the three fields name, or `AttemptRefError` naming them as they were written."""
    try:
        call_id(call)
    except CallIdError:
        raise AttemptRefError(f"{call}/{branch}/{attempt}") from None
    if (branch and group_fault(branch) is not None) or attempt < 1:
        raise AttemptRefError(f"{call}/{branch}/{attempt}")
    return AttemptRef(call, branch, attempt)
