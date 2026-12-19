"""Why a responder stopped serving."""

from __future__ import annotations

import enum
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Sequence

    from ostrel.outcome import RejectReason, RpcCode
    from ostrel.responder.violation import SessionViolation
    from ostrel.token import TokenError


class ServeFault(enum.Enum):
    HANDLERS = enum.auto()
    REGISTRATION = enum.auto()
    NO_TOKEN = enum.auto()
    REFUSED = enum.auto()
    REGISTRATION_REFUSED = enum.auto()
    ONE_REGISTRATION_REFUSED = enum.auto()
    VIOLATED = enum.auto()
    STOPPED_BEFORE_READY = enum.auto()
    """What only `Ready.wait` answers: the responder stopped without an error before the node
    accepted every registration, or was dropped without being run. `Serve.run` and
    `Serve.run_until` never raise it."""


class ServeError(Exception):
    """A responder that stopped serving, and why."""

    def __init__(  # noqa: PLR0913
        self,
        fault: ServeFault,
        message: str,
        *,
        cause: Exception | None = None,
        code: RpcCode | None = None,
        reason: RejectReason | None = None,
        violations: Sequence[str] = (),
        contract: str | None = None,
        group: str | None = None,
    ) -> None:
        super().__init__(message)
        self.fault = fault
        self.cause = cause
        self.code = code
        self.reason = reason
        self.violations = tuple(violations)
        self.contract = contract
        self.group = group

    @classmethod
    def handlers(cls, cause: Exception) -> ServeError:
        return cls(ServeFault.HANDLERS, str(cause), cause=cause)

    @classmethod
    def registration(cls, cause: Exception) -> ServeError:
        return cls(ServeFault.REGISTRATION, str(cause), cause=cause)

    @classmethod
    def no_token(cls, cause: TokenError) -> ServeError:
        return cls(ServeFault.NO_TOKEN, f"the responder has no access token: {cause}", cause=cause)

    @classmethod
    def refused(cls, code: RpcCode, message: str) -> ServeError:
        return cls(
            ServeFault.REFUSED,
            f"the node refused the session {code.debug_name}: {message}",
            code=code,
        )

    @classmethod
    def registration_refused(cls, reason: RejectReason, violations: Sequence[str]) -> ServeError:
        return cls(
            ServeFault.REGISTRATION_REFUSED,
            f"the node refused the registration {reason.name}: {', '.join(violations)}",
            reason=reason,
            violations=violations,
        )

    @classmethod
    def one_registration_refused(
        cls, contract: str, group: str, reason: RejectReason, violations: Sequence[str]
    ) -> ServeError:
        return cls(
            ServeFault.ONE_REGISTRATION_REFUSED,
            f"the node refused the registration of `{contract}` in the group `{group}` "
            f"{reason.name}: {', '.join(violations)}",
            reason=reason,
            violations=violations,
            contract=contract,
            group=group,
        )

    @classmethod
    def violated(cls, violation: SessionViolation) -> ServeError:
        return cls(
            ServeFault.VIOLATED,
            f"the node broke the session protocol: {violation}",
            cause=violation,
        )

    @classmethod
    def stopped_before_ready(cls) -> ServeError:
        return cls(
            ServeFault.STOPPED_BEFORE_READY,
            "the responder stopped before the node accepted every registration",
        )
