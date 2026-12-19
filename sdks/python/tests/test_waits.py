"""The names of the timers are an interface: a conformance driver orders time by them."""

from __future__ import annotations

from ostrel import waits
from ostrel.timing import Wait

NAMES = {
    "KEEPALIVE_SILENCE": "sdk-keepalive-silence",
    "DETACH_GRACE": "sdk-detach-grace",
    "CALL_DEADLINE": "sdk-call-deadline",
    "RESUBMISSION_WINDOW": "sdk-resubmission-window",
    "RESUBMISSION_BACKOFF": "sdk-resubmission-backoff",
    "RPC_ATTEMPT": "sdk-rpc-attempt",
    "REATTACH_BACKOFF": "sdk-reattach-backoff",
    "REATTACH_DEADLINE": "sdk-reattach-deadline",
    "REATTACH_ATTEMPT": "sdk-reattach-attempt",
    "SESSION_OPEN": "sdk-session-open",
    "TOKEN_REQUEST": "sdk-token-request",
    "SESSION_HEARTBEAT": "sdk-session-heartbeat",
    "SESSION_PROGRESS": "sdk-session-progress",
    "SESSION_RESULT_RETRY": "sdk-session-result-retry",
    "SESSION_DRAIN": "sdk-session-drain",
    "SESSION_SETTLE": "sdk-session-settle",
    "RECONNECT_BACKOFF": "sdk-reconnect-backoff",
    "RECONNECT_DEADLINE": "sdk-reconnect-deadline",
    "AUTHORITY_RELOAD": "sdk-authority-reload",
    "HANDLER_DEADLINE": "sdk-handler-deadline",
    "CONNECT": "sdk-connect",
}


def test_every_timer_has_the_name_the_conformance_drivers_order_time_by() -> None:
    named = {name: wait.name for name, wait in vars(waits).items() if isinstance(wait, Wait)}
    assert named == NAMES
