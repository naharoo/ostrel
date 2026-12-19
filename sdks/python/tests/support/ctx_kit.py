"""A `Ctx` of an invocation, with the stop and the progress slot a test moves."""

from __future__ import annotations

from ostrel.responder.ctx import Ctx, ProgressSlot
from ostrel.responder.stop import Stop

from ostrel.responder.details import CallDetails, ForwardedToken, Identity
from ostrel.responder.ids import AttemptRef
from ostrel.responder.signal import Signal
from support import session_frames as s

ATTEMPT = AttemptRef(s.CALL, "", 3)
CLIENT = Identity("billing", {"team": "a"}, None)
USER = Identity("u1", {}, None)


def details(**changes: object) -> CallDetails:
    fields: dict[str, object] = {
        "attempt": ATTEMPT,
        "deadline": 100.0,
        "attempt_deadline": 90.0,
        "declared_errors": ("acme.A", "acme.B"),
        "request_type": "acme.Req",
        "response_type": "acme.Resp",
        "idempotency_key": "key-1",
        "metadata": {"k": "v"},
        "client": CLIENT,
        "user": USER,
        "tenant": "t1",
        "forwarded_token": ForwardedToken("tok"),
    }
    fields.update(changes)
    return CallDetails(**fields)  # type: ignore[arg-type]


def made(**changes: object) -> tuple[Ctx, Stop, ProgressSlot, Signal]:
    wake = Signal()
    stop, slot = Stop(), ProgressSlot(wake)
    return Ctx(details(**changes), stop, slot), stop, slot, wake
