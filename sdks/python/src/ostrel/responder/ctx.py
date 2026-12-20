"""What a handler is told about the invocation it serves, and the one thing it tells back while it
runs."""

from __future__ import annotations

import logging
from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel.responder.handler_error import HandlerCancelled

if TYPE_CHECKING:
    from collections.abc import Mapping

    from ostrel.responder.cancelled import Cancelled
    from ostrel.responder.details import CallDetails, ForwardedToken, Identity
    from ostrel.responder.signal import Signal
    from ostrel.responder.stop import Stop

MAX_PROGRESS_MESSAGE_CHARACTERS = 256
MAX_PERCENT = 100
_LOG = logging.getLogger("ostrel.responder")


@dataclass(frozen=True)
class Progress:
    """What a handler reported about how far it is."""

    percent: int | None
    message: str


def _refusal(percent: int | None, message: str) -> str | None:
    if percent is not None and percent > MAX_PERCENT:
        return f"a progress of {percent} percent is more than {MAX_PERCENT}"
    if percent is not None and percent < 0:
        return f"a progress of {percent} percent is less than 0"
    if len(message) > MAX_PROGRESS_MESSAGE_CHARACTERS:
        return (
            f"a progress message of {len(message)} characters is longer than the "
            f"{MAX_PROGRESS_MESSAGE_CHARACTERS} allowed"
        )
    return None


class ProgressSlot:
    """The latest progress of one attempt that was not sent yet, and the wake that tells the
    session so."""

    def __init__(self, wake: Signal) -> None:
        self._latest: Progress | None = None
        self._wake = wake
        self._refusal_logged = False

    def log_first_refusal(self, call_id: str, refused: str) -> None:
        if self._refusal_logged:
            return
        self._refusal_logged = True
        _LOG.warning(
            "a progress report of the call %s was dropped: %s; the reports of this invocation "
            "that are refused later are dropped without a log",
            call_id,
            refused,
        )

    def record(self, progress: Progress) -> None:
        self._latest = progress
        self._wake.notify()

    def take(self) -> Progress | None:
        latest, self._latest = self._latest, None
        return latest

    def is_waiting(self) -> bool:
        return self._latest is not None


class Ctx:
    """What a handler is told about the invocation it serves. The runtime builds one from each
    invocation; no handler builds its own."""

    def __init__(self, details: CallDetails, stop: Stop, progress: ProgressSlot) -> None:
        self._details = details
        self._stop = stop
        self._progress = progress

    @property
    def call_id(self) -> str:
        return self._details.attempt.call_id

    @property
    def attempt(self) -> int:
        return self._details.attempt.attempt

    @property
    def idempotency_key(self) -> str | None:
        return self._details.idempotency_key

    @property
    def deadline(self) -> float:
        """When the call ends whatever happens, or when the attempt does if that is sooner, as
        seconds since the epoch."""
        return self._details.deadline

    @property
    def attempt_deadline(self) -> float | None:
        """When this attempt ends if the op's attempt timeout is what ends it; none where the op
        has no attempt timeout."""
        return self._details.attempt_deadline

    @property
    def declared_errors(self) -> tuple[str, ...]:
        """The protobuf names of the errors the op declares, in the order the contract lists
        them."""
        return self._details.declared_errors

    @property
    def request_type(self) -> str:
        return self._details.request_type

    @property
    def response_type(self) -> str:
        return self._details.response_type

    @property
    def client(self) -> Identity:
        return self._details.client

    @property
    def user(self) -> Identity | None:
        """The end user the call is made for, if it is made for one."""
        return self._details.user

    @property
    def tenant(self) -> str:
        return self._details.tenant

    @property
    def metadata(self) -> Mapping[str, str]:
        return self._details.metadata

    @property
    def forwarded_token(self) -> ForwardedToken | None:
        return self._details.forwarded_token

    def is_cancelled(self) -> bool:
        return self._stop.reason is not None

    def cancellation(self) -> Cancelled | None:
        """Why the attempt is being stopped, once it is."""
        return self._stop.reason

    def cancelled_error(self) -> HandlerCancelled:
        """The exception a handler raises to report that it stopped because the call was
        cancelled."""
        return HandlerCancelled()

    async def cancelled(self) -> Cancelled:
        """Waits until the attempt is stopped, whether by a cancel, by its deadline, because the
        node no longer holds it or because the responder is shutting down."""
        return await self._stop.wait()

    def progress(self, percent: int | None = None, message: str = "") -> None:
        """Tells the node how far the handler is, at most once a second per attempt: reports in
        between are replaced by the latest. A report the node would refuse is dropped, and the
        first of an invocation is logged."""
        refused = _refusal(percent, message)
        if refused is not None:
            self._progress.log_first_refusal(self.call_id, refused)
            return
        self._progress.record(Progress(percent, message))
