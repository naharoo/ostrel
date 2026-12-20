from __future__ import annotations

import logging

import pytest

from ostrel.responder.cancelled import DeadlinePassed, Gone, Requested
from ostrel.responder.ctx import MAX_PROGRESS_MESSAGE_CHARACTERS, Progress
from ostrel.responder.details import ForwardedToken
from ostrel.responder.handler_error import HandlerCancelled
from support import session_frames as s
from support.aio import async_test, bounded
from support.ctx_kit import CLIENT, USER, made


def test_a_ctx_tells_a_handler_what_the_invocation_told_the_runtime() -> None:
    ctx = made()[0]
    assert (ctx.call_id, ctx.attempt) == (s.CALL, 3)
    assert ctx.idempotency_key == "key-1"
    assert (ctx.deadline, ctx.attempt_deadline) == (100.0, 90.0)
    assert ctx.declared_errors == ("acme.A", "acme.B")
    assert (ctx.request_type, ctx.response_type) == ("acme.Req", "acme.Resp")
    assert (ctx.client, ctx.user, ctx.tenant) == (CLIENT, USER, "t1")
    assert ctx.metadata == {"k": "v"}
    assert ctx.forwarded_token == ForwardedToken("tok")


def test_what_the_invocation_did_not_say_reads_as_none() -> None:
    ctx = made(
        idempotency_key=None, attempt_deadline=None, user=None, forwarded_token=None, tenant=""
    )[0]
    assert (ctx.idempotency_key, ctx.attempt_deadline, ctx.user) == (None, None, None)
    assert (ctx.forwarded_token, ctx.tenant) == (None, "")


def test_a_ctx_is_not_cancelled_until_the_attempt_is_stopped_and_says_why_then() -> None:
    ctx, stop, _slot, _wake = made()
    assert not ctx.is_cancelled()
    assert ctx.cancellation() is None
    stop.set(Requested("by the caller"))
    stop.set(Gone())
    assert ctx.is_cancelled()
    assert ctx.cancellation() == Requested("by the caller")


@async_test
async def test_waiting_for_the_cancellation_returns_why_the_attempt_was_stopped() -> None:
    ctx, stop, _slot, _wake = made()
    stop.set(DeadlinePassed())
    assert await bounded("the cancellation", ctx.cancelled()) == DeadlinePassed()


def test_the_error_that_reports_a_cancellation_is_the_one_the_runtime_reads() -> None:
    ctx = made()[0]
    assert isinstance(ctx.cancelled_error(), HandlerCancelled)


def test_progress_is_kept_as_the_latest_and_wakes_the_session() -> None:
    ctx, _stop, slot, wake = made()
    assert slot.take() is None
    assert not slot.is_waiting()
    ctx.progress(10, "ten")
    ctx.progress(None, "")
    assert wake.is_notified()
    assert slot.is_waiting()
    assert slot.take() == Progress(None, "")
    assert slot.take() is None
    assert not slot.is_waiting()


def test_the_most_progress_and_the_longest_message_are_taken() -> None:
    ctx, _stop, slot, _wake = made()
    ctx.progress(100, "x" * MAX_PROGRESS_MESSAGE_CHARACTERS)
    assert slot.take() == Progress(100, "x" * 256)
    ctx.progress(0, "é" * 256)
    assert slot.take() == Progress(0, "é" * 256)


@pytest.mark.parametrize(
    ("percent", "message", "logged"),
    [
        (101, "", "a progress of 101 percent is more than 100"),
        (-1, "", "a progress of -1 percent is less than 0"),
        (5, "x" * 257, "a progress message of 257 characters is longer than the 256 allowed"),
    ],
)
def test_progress_the_node_would_refuse_is_dropped_and_the_first_is_logged(
    percent: int, message: str, logged: str, caplog: pytest.LogCaptureFixture
) -> None:
    ctx, _stop, slot, wake = made()
    with caplog.at_level(logging.WARNING, logger="ostrel.responder"):
        ctx.progress(percent, message)
        ctx.progress(percent, message)
    assert slot.take() is None
    assert not wake.is_notified()
    [record] = caplog.records
    assert record.getMessage() == (
        f"a progress report of the call {s.CALL} was dropped: {logged}; the reports of this "
        "invocation that are refused later are dropped without a log"
    )
