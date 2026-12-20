from __future__ import annotations

import asyncio
import logging
from typing import TYPE_CHECKING

import pytest
from opentelemetry import trace

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import OutcomeCode
from ostrel.responder.attempts import (
    PROGRESS_GAP,
    Ack,
    Acknowledged,
    Attempts,
    AttemptsError,
)
from ostrel.responder.cancelled import (
    DeadlinePassed,
    DrainTimeout,
    Gone,
    Requested,
    StreamEnded,
)
from ostrel.responder.ctx import Ctx, Progress
from ostrel.responder.handled import CancelReported, DeclaredReply, Handled, Response, Undeclared
from ostrel.responder.handlers import Handler
from ostrel.responder.reported import Failed
from ostrel.timing import Moment, Time
from ostrel.waits import HANDLER_DEADLINE
from support.aio import async_test, bounded
from support.attempt_kit import (
    FIRST,
    SECOND,
    STREAM_OP,
    THIRD,
    Gate,
    handler_of,
    invoked,
    raising,
    returning,
)
from support.manual_time import ManualTime

if TYPE_CHECKING:
    from ostrel.responder.ids import AttemptRef


def made() -> tuple[Attempts, ManualTime]:
    source = ManualTime()
    return Attempts(Time(source), trace.NoOpTracer()), source


async def finished(attempts: Attempts) -> object:
    return await bounded("a handler to finish", attempts.finish_next())


@async_test
async def test_a_started_handler_is_given_its_ctx_and_its_result_is_then_due() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(payload=b"hello"), gate.handler())
    await bounded("the handler to start", gate.started.wait())
    assert gate.payloads == [b"hello"]
    assert gate.ctx is not None
    assert (gate.ctx.call_id, gate.ctx.attempt) == (FIRST.call_id, 1)
    assert attempts.in_flight() == [FIRST]
    assert attempts.due_results() == []
    gate.open.set()
    assert await finished(attempts) == FIRST
    assert attempts.due_results() == [(FIRST, Response(b"answer"))]
    assert attempts.due_results() == []
    assert attempts.in_flight() == [FIRST]


@async_test
async def test_an_attempt_the_responder_already_holds_is_refused_whether_running_or_awaiting() -> (
    None
):
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    with pytest.raises(AttemptsError) as running:
        attempts.start(invoked(), gate.handler())
    assert str(running.value) == f"the attempt {FIRST} is already running"
    gate.open.set()
    await finished(attempts)
    attempts.due_results()
    with pytest.raises(AttemptsError):
        attempts.start(invoked(), gate.handler())
    with pytest.raises(AttemptsError):
        attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    assert not attempts.is_empty()


@async_test
async def test_a_handler_that_answers_with_each_kind_of_answer_is_reported_as_it_is() -> None:
    attempts, _source = made()
    declared = DeclaredReply("acme.E", b"p", retryable=True, message="m")
    answers: dict[AttemptRef, Handled] = {
        FIRST: Response(b"r"),
        SECOND: declared,
        THIRD: CancelReported(),
    }
    for attempt, answer in answers.items():
        attempts.start(invoked(call=attempt.call_id), returning(answer))
    for _ in answers:
        await finished(attempts)
    assert attempts.due_results() == list(answers.items())


@async_test
async def test_an_error_the_op_does_not_declare_is_logged_and_reported_without_its_description(
    caplog: pytest.LogCaptureFixture,
) -> None:
    attempts, _source = made()
    attempts.start(invoked(), returning(Undeclared("the secret the handler knew")))
    with caplog.at_level(logging.ERROR, logger="ostrel.responder"):
        await finished(attempts)
    assert attempts.due_results() == [(FIRST, Failed.UNDECLARED)]
    [record] = caplog.records
    assert record.getMessage() == (
        f"a handler of the call {FIRST.call_id} failed with an error the op does not declare: "
        "the secret the handler knew"
    )


@async_test
async def test_a_handler_that_raises_panicked_and_is_reported_so_with_the_cause_logged(
    caplog: pytest.LogCaptureFixture,
) -> None:
    attempts, _source = made()
    attempts.start(invoked(), raising(RuntimeError("the secret the handler knew")))
    with caplog.at_level(logging.ERROR, logger="ostrel.responder"):
        await finished(attempts)
    assert attempts.due_results() == [(FIRST, Failed.PANICKED)]
    [record] = caplog.records
    assert record.getMessage() == (
        f"a handler of the call {FIRST.call_id} panicked: the secret the handler knew"
    )
    assert record.exc_info is not None


@async_test
async def test_an_invocation_of_a_stream_for_a_unary_handler_is_reported_failed() -> None:
    attempts, _source = made()
    streamed = invoked(op=STREAM_OP, pattern=pb.REQUEST_STREAM)
    attempts.start(streamed, returning(Response(b""), STREAM_OP))
    assert attempts.due_results() == [(FIRST, Failed.WRONG_PATTERN)]


@async_test
async def test_a_unary_invocation_for_a_handler_of_a_stream_is_reported_failed() -> None:
    attempts, _source = made()

    async def serve(*_args: object) -> Response:
        return Response(b"")

    attempts.start(invoked(op=STREAM_OP), Handler.request_stream(STREAM_OP, serve))
    assert attempts.due_results() == [(FIRST, Failed.WRONG_PATTERN)]


@async_test
async def test_a_failure_with_no_handler_to_run_is_reported_like_any_other_result() -> None:
    attempts, _source = made()
    attempts.report_unrunnable(SECOND, Failed.NO_HANDLER)
    attempts.report_unrunnable(FIRST, Failed.UNKNOWN_REGISTRATION)
    assert attempts.due_results() == [
        (FIRST, Failed.UNKNOWN_REGISTRATION),
        (SECOND, Failed.NO_HANDLER),
    ]


@async_test
async def test_results_are_due_in_the_order_of_the_attempts_whatever_order_they_ended_in() -> None:
    attempts, _source = made()
    gates = {attempt: Gate() for attempt in (THIRD, FIRST, SECOND)}
    for attempt, gate in gates.items():
        attempts.start(invoked(call=attempt.call_id), gate.handler())
    for attempt in (SECOND, THIRD, FIRST):
        await bounded("start", gates[attempt].started.wait())
        gates[attempt].open.set()
        await finished(attempts)
    assert [attempt for attempt, _ in attempts.due_results()] == [FIRST, SECOND, THIRD]
    assert attempts.in_flight() == [FIRST, SECOND, THIRD]


@async_test
async def test_a_stop_tells_the_handler_why_and_the_first_reason_is_the_one_it_keeps() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    await bounded("start", gate.started.wait())
    attempts.stop(FIRST, Requested("by the caller"))
    attempts.stop(FIRST, DeadlinePassed())
    assert gate.ctx is not None
    assert gate.ctx.cancellation() == Requested("by the caller")
    attempts.stop(SECOND, Gone())


@async_test
async def test_the_deadline_of_the_attempt_stops_the_handler_but_never_by_force() -> None:
    attempts, source = made()
    gate = Gate()
    attempts.start(invoked(time_left=5.0), gate.handler())
    await bounded("start", gate.started.wait())
    await source.until_asleep(HANDLER_DEADLINE)
    assert gate.ctx is not None
    assert gate.ctx.cancellation() is None
    source.advance(5.0)
    assert await bounded("the deadline", gate.ctx.cancelled()) == DeadlinePassed()
    gate.open.set()
    assert await finished(attempts) == FIRST
    assert attempts.due_results() == [(FIRST, Response(b"answer"))]


@async_test
async def test_an_attempt_with_no_time_left_is_stopped_before_its_handler_runs() -> None:
    attempts, source = made()
    gate = Gate()
    attempts.start(invoked(time_left=0.0), gate.handler())
    await bounded("start", gate.started.wait())
    assert gate.ctx is not None
    assert await bounded("the deadline", gate.ctx.cancelled()) == DeadlinePassed()
    assert source.started(HANDLER_DEADLINE) == 0


@async_test
async def test_an_attempt_the_node_told_no_time_left_for_has_no_deadline_timer() -> None:
    attempts, source = made()
    gate = Gate()
    attempts.start(invoked(time_left=None), gate.handler())
    await bounded("start", gate.started.wait())
    assert source.started(HANDLER_DEADLINE) == 0
    gate.open.set()
    await finished(attempts)


@async_test
async def test_a_handler_that_finishes_first_never_hears_its_deadline() -> None:
    attempts, source = made()
    attempts.start(invoked(time_left=5.0), returning(Response(b"r")))
    await finished(attempts)
    source.advance(5.0)
    assert source.ended(HANDLER_DEADLINE) == 0


async def ended(attempts: Attempts) -> None:
    await bounded("the handlers to end", asyncio.wait(set(attempts._tasks)))


async def held_attempt() -> tuple[Attempts, ManualTime]:
    attempts, source = made()

    async def run(ctx: Ctx, _payload: bytes) -> CancelReported:
        await ctx.cancelled()
        return CancelReported()

    attempts.start(invoked(time_left=1.0), handler_of(run))
    await source.until_asleep(HANDLER_DEADLINE)
    source.advance(1.0)
    await ended(attempts)
    assert attempts.collect() == []
    return attempts, source


@async_test
async def test_a_cancellation_returned_after_a_deadline_only_this_runtime_noticed_is_held() -> None:
    attempts, _source = await held_attempt()
    assert attempts.due_results() == []
    assert attempts.in_flight() == [FIRST]
    assert attempts.next_progress_due(Moment(0) + 0.0) is None


@async_test
async def test_a_held_attempt_is_released_by_the_cancel_the_node_asks_for() -> None:
    attempts, _source = await held_attempt()
    attempts.stop(FIRST, Requested("now asked"))
    assert attempts.due_results() == [(FIRST, CancelReported())]


@async_test
async def test_a_held_attempt_is_released_by_the_stream_ending_too() -> None:
    attempts, _source = await held_attempt()
    attempts.stop(FIRST, StreamEnded(OutcomeCode.STREAM_INTERRUPTED, ""))
    assert attempts.due_results() == [(FIRST, CancelReported())]


@async_test
async def test_a_held_attempt_is_not_released_by_a_stop_that_is_no_ask_of_the_node() -> None:
    attempts, _source = await held_attempt()
    attempts.stop(FIRST, Gone())
    assert attempts.due_results() == []
    assert attempts.in_flight() == [FIRST]


@async_test
async def test_a_held_attempt_is_gone_once_the_node_says_so() -> None:
    attempts, _source = await held_attempt()
    attempts.gone(FIRST)
    assert attempts.in_flight() == []
    assert attempts.due_results() == []


@async_test
async def test_a_cancellation_returned_after_the_node_asked_for_it_is_reported_at_once() -> None:
    attempts, source = made()

    async def run(ctx: Ctx, _payload: bytes) -> CancelReported:
        await ctx.cancelled()
        return CancelReported()

    attempts.start(invoked(time_left=1.0), handler_of(run))
    await source.until_asleep(HANDLER_DEADLINE)
    attempts.stop(FIRST, Requested("asked"))
    await ended(attempts)
    assert attempts.collect() == [FIRST]
    assert attempts.due_results() == [(FIRST, CancelReported())]


@async_test
async def test_a_cancellation_nothing_asked_for_is_reported_as_it_is() -> None:
    attempts, _source = made()
    attempts.start(invoked(), returning(CancelReported()))
    await ended(attempts)
    assert attempts.collect() == [FIRST]
    assert attempts.due_results() == [(FIRST, CancelReported())]


@async_test
async def test_a_node_that_forgot_the_attempt_gets_no_result_and_the_handler_is_told() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    await bounded("start", gate.started.wait())
    attempts.gone(FIRST)
    attempts.gone(FIRST)
    assert gate.ctx is not None
    assert gate.ctx.cancellation() == Gone()
    assert attempts.in_flight() == []
    assert attempts.is_empty()
    gate.open.set()
    await ended_forgotten(gate)
    assert attempts.collect() == []


async def ended_forgotten(gate: Gate) -> None:
    await bounded("the forgotten handler to return", gate.returned.wait())


@pytest.mark.parametrize(
    ("ack", "outcome", "kept"),
    [
        (Ack(accepted=True, retry=False), Acknowledged.ACCEPTED, False),
        (Ack(accepted=True, retry=True), Acknowledged.ACCEPTED, False),
        (Ack(accepted=False, retry=False), Acknowledged.REFUSED, False),
        (Ack(accepted=False, retry=True), Acknowledged.SEND_AGAIN, True),
    ],
)
def test_what_the_node_answered_a_result_with_decides_whether_the_attempt_is_kept(
    ack: Ack, outcome: Acknowledged, *, kept: bool
) -> None:
    attempts, _source = made()
    attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    attempts.due_results()
    assert attempts.acknowledged(FIRST, ack) is outcome
    assert (attempts.in_flight() == [FIRST]) is kept


def test_an_acknowledgement_of_an_attempt_that_was_never_reported_changes_nothing() -> None:
    attempts, _source = made()
    assert attempts.acknowledged(FIRST, Ack(accepted=True, retry=False)) is Acknowledged.UNKNOWN
    attempts.report_unrunnable(SECOND, Failed.NO_HANDLER)
    assert attempts.acknowledged(FIRST, Ack(accepted=True, retry=False)) is Acknowledged.UNKNOWN
    assert attempts.in_flight() == [SECOND]


@async_test
async def test_an_attempt_still_running_cannot_be_acknowledged() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    assert attempts.acknowledged(FIRST, Ack(accepted=True, retry=False)) is Acknowledged.UNKNOWN
    assert attempts.in_flight() == [FIRST]


def test_a_result_the_node_asks_for_again_waits_a_doubling_backoff_up_to_the_cap() -> None:
    attempts, source = made()
    attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    attempts.resend_within(1.0)
    waits: list[float] = []
    for _ in range(6):
        attempts.due_results()
        attempts.acknowledged(FIRST, Ack(accepted=False, retry=True))
        due = attempts.next_retry_due()
        assert due is not None
        waits.append(round(due - source.now(), 6))
        source.advance(due - source.now())
        attempts.retry_due(source.now())
    assert waits == [0.1, 0.2, 0.4, 0.8, 1.0, 1.0]


def test_the_backoff_of_a_result_asked_for_again_starts_at_a_tenth_of_a_second_by_default() -> None:
    attempts, source = made()
    attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    for expected in (0.1, 0.2, 0.4, 0.8, 1.6, 3.2, 6.4, 10.0, 10.0):
        attempts.due_results()
        attempts.acknowledged(FIRST, Ack(accepted=False, retry=True))
        due = attempts.next_retry_due()
        assert due is not None
        assert round(due - source.now(), 6) == expected
        attempts.retry_due(due)


def test_a_result_asked_for_again_is_not_due_before_its_backoff_has_passed() -> None:
    attempts, source = made()
    attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    attempts.due_results()
    attempts.acknowledged(FIRST, Ack(accepted=False, retry=True))
    source.advance(0.05)
    attempts.retry_due(source.now())
    assert attempts.due_results() == []
    source.advance(0.05)
    attempts.retry_due(source.now())
    assert attempts.due_results() == [(FIRST, Failed.NO_HANDLER)]
    assert attempts.next_retry_due() is None


def test_the_earliest_retry_is_the_one_that_is_next_due() -> None:
    attempts, source = made()
    attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    attempts.due_results()
    attempts.acknowledged(FIRST, Ack(accepted=False, retry=True))
    source.advance(0.05)
    attempts.report_unrunnable(SECOND, Failed.NO_HANDLER)
    attempts.due_results()
    attempts.acknowledged(SECOND, Ack(accepted=False, retry=True))
    assert attempts.next_retry_due() == (Moment(0) + 0.1)


def test_a_node_that_never_saw_the_results_gets_every_one_sent_again_with_the_backoff_reset() -> (
    None
):
    attempts, source = made()
    attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    attempts.report_unrunnable(SECOND, Failed.NO_HANDLER)
    attempts.due_results()
    attempts.acknowledged(FIRST, Ack(accepted=False, retry=True))
    attempts.acknowledged(FIRST, Ack(accepted=False, retry=True))
    attempts.resend_all()
    assert attempts.next_retry_due() is None
    assert [attempt for attempt, _ in attempts.due_results()] == [FIRST, SECOND]
    attempts.acknowledged(FIRST, Ack(accepted=False, retry=True))
    due = attempts.next_retry_due()
    assert due is not None
    assert round(due - source.now(), 6) == 0.1


@async_test
async def test_resending_everything_leaves_a_running_attempt_alone() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    attempts.resend_all()
    assert attempts.due_results() == []


@async_test
async def test_a_drain_timeout_stops_what_still_runs_of_the_owned_attempts_and_fails_them() -> None:
    attempts, _source = made()
    owned, other = Gate(), Gate()
    attempts.start(invoked(), owned.handler())
    attempts.start(invoked(call=SECOND.call_id), other.handler())
    await bounded("start", owned.started.wait())
    await bounded("start", other.started.wait())
    attempts.stop_for_drain(lambda attempt: attempt == FIRST)
    assert owned.ctx is not None
    assert owned.ctx.cancellation() == DrainTimeout()
    assert other.ctx is not None
    assert other.ctx.cancellation() is None
    assert attempts.due_results() == [(FIRST, Failed.DRAIN_TIMEOUT)]
    assert attempts.in_flight() == [FIRST, SECOND]


@async_test
async def test_a_drain_timeout_first_takes_what_the_handlers_that_finished_answered() -> None:
    attempts, _source = made()
    attempts.start(invoked(), returning(Response(b"in time")))
    await ended(attempts)
    attempts.stop_for_drain(lambda _attempt: True)
    assert attempts.due_results() == [(FIRST, Response(b"in time"))]


@async_test
async def test_a_drain_timeout_leaves_a_result_already_reported_as_it_is() -> None:
    attempts, _source = made()
    attempts.report_unrunnable(FIRST, Failed.NO_HANDLER)
    attempts.stop_for_drain(lambda _attempt: True)
    assert attempts.due_results() == [(FIRST, Failed.NO_HANDLER)]


@async_test
async def test_progress_is_due_once_per_gap_and_only_while_the_handler_runs() -> None:
    attempts, source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    await bounded("start", gate.started.wait())
    assert gate.ctx is not None
    assert attempts.next_progress_due(source.now()) is None
    gate.ctx.progress(10, "ten")
    assert attempts.next_progress_due(source.now()) == (Moment(0) + 0.0)
    assert attempts.due_progress(source.now()) == [(FIRST, Progress(10, "ten"))]
    gate.ctx.progress(20, "twenty")
    gate.ctx.progress(30, "thirty")
    assert PROGRESS_GAP == 1.0
    assert attempts.next_progress_due(source.now()) == (Moment(0) + 1.0)
    assert attempts.due_progress(source.now()) == []
    source.advance(0.999)
    assert attempts.due_progress(source.now()) == []
    source.advance(0.001)
    assert attempts.due_progress(source.now()) == [(FIRST, Progress(30, "thirty"))]
    assert attempts.next_progress_due(source.now()) is None


@async_test
async def test_progress_of_several_attempts_is_listed_in_the_order_of_the_attempts() -> None:
    attempts, source = made()
    gates = {attempt: Gate() for attempt in (SECOND, FIRST)}
    for attempt, gate in gates.items():
        attempts.start(invoked(call=attempt.call_id), gate.handler())
        await bounded("start", gate.started.wait())
        assert gate.ctx is not None
        gate.ctx.progress(1, attempt.call_id[-1])
    assert [attempt for attempt, _ in attempts.due_progress(source.now())] == [FIRST, SECOND]


@async_test
async def test_progress_a_finished_handler_reported_last_is_not_sent() -> None:
    attempts, source = made()

    async def run(ctx: Ctx, _payload: bytes) -> Response:
        ctx.progress(50, "half")
        return Response(b"r")

    attempts.start(invoked(), handler_of(run))
    await finished(attempts)
    assert attempts.due_progress(source.now()) == []
    assert attempts.next_progress_due(source.now()) is None


@async_test
async def test_progress_wakes_the_session_through_the_signal_the_attempts_hand_out() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    await bounded("start", gate.started.wait())
    assert gate.ctx is not None
    wake = attempts.progress_wake()
    assert not wake.is_notified()
    gate.ctx.progress(1, "")
    assert wake.is_notified()
    assert attempts.progress_wake() is wake


@async_test
async def test_a_handler_that_finished_for_an_attempt_the_node_forgot_is_skipped() -> None:
    attempts, _source = made()
    attempts.start(invoked(), returning(Response(b"first")))
    await ended(attempts)
    attempts.stop_for_drain(lambda _attempt: False)
    attempts.gone(FIRST)
    attempts.start(invoked(call=SECOND.call_id), returning(Response(b"second")))
    assert await finished(attempts) == SECOND


@async_test
async def test_a_handler_the_drain_timeout_cancelled_ends_with_nothing_to_report() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    await bounded("start", gate.started.wait())
    attempts.stop_for_drain(lambda _attempt: True)
    await ended(attempts)
    assert attempts.collect() == []
    assert attempts.due_results() == [(FIRST, Failed.DRAIN_TIMEOUT)]


async def stubborn_drain() -> tuple[Attempts, Gate]:
    attempts, _source = made()
    started, release = asyncio.Event(), asyncio.Event()

    async def run(_ctx: Ctx, _payload: bytes) -> Response:
        started.set()
        while not release.is_set():
            try:
                await release.wait()
            except asyncio.CancelledError:
                continue
        return Response(b"too late")

    gate = Gate()
    gate.started, gate.open = started, release
    attempts.start(invoked(), handler_of(run))
    await bounded("start", started.wait())
    attempts.stop_for_drain(lambda _attempt: True)
    return attempts, gate


@async_test
async def test_an_answer_that_comes_after_the_drain_timeout_does_not_replace_the_failure() -> None:
    attempts, gate = await stubborn_drain()
    gate.open.set()
    await ended(attempts)
    assert attempts.collect() == []
    assert attempts.due_results() == [(FIRST, Failed.DRAIN_TIMEOUT)]


@async_test
async def test_an_answer_that_comes_after_the_attempt_was_acknowledged_is_dropped() -> None:
    attempts, gate = await stubborn_drain()
    attempts.due_results()
    assert attempts.acknowledged(FIRST, Ack(accepted=True, retry=False)) is Acknowledged.ACCEPTED
    gate.open.set()
    await ended(attempts)
    assert attempts.collect() == []
    assert attempts.in_flight() == []


@async_test
async def test_a_handler_of_a_forgotten_attempt_that_is_cancelled_ends_quietly() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    await bounded("start", gate.started.wait())
    attempts.gone(FIRST)
    orphans = set(attempts._orphans)
    assert len(orphans) == 1
    for orphan in orphans:
        orphan.cancel()
    await bounded("the orphan to end", asyncio.wait(orphans))
    assert attempts._orphans == set()


@async_test
async def test_a_running_attempt_that_reported_no_progress_has_none_due() -> None:
    attempts, source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())
    await bounded("start", gate.started.wait())
    assert attempts.due_progress(source.now()) == []


@async_test
async def test_a_cancellation_after_a_deadline_the_node_also_asked_for_is_reported() -> None:
    attempts, source = made()

    noticed, release = asyncio.Event(), asyncio.Event()

    async def run(ctx: Ctx, _payload: bytes) -> CancelReported:
        await ctx.cancelled()
        noticed.set()
        await release.wait()
        return CancelReported()

    attempts.start(invoked(time_left=1.0), handler_of(run))
    await source.until_asleep(HANDLER_DEADLINE)
    source.advance(1.0)
    await bounded("the deadline to reach the handler", noticed.wait())
    attempts.stop(FIRST, Requested("asked later"))
    release.set()
    await ended(attempts)
    assert attempts.collect() == [FIRST]
    assert attempts.due_results() == [(FIRST, CancelReported())]


@async_test
async def test_a_cancellation_nothing_asked_for_before_the_deadline_is_reported_at_once() -> None:
    attempts, _source = made()
    attempts.start(invoked(time_left=1.0), returning(CancelReported()))
    await ended(attempts)
    assert attempts.collect() == [FIRST]
    assert attempts.due_results() == [(FIRST, CancelReported())]


@async_test
async def test_a_handler_that_finished_for_an_attempt_forgotten_before_it_is_collected() -> None:
    attempts, _source = made()
    attempts.start(invoked(), returning(Response(b"first")))
    await ended(attempts)
    attempts.stop_for_drain(lambda _attempt: False)
    attempts.gone(FIRST)
    assert attempts.collect() == []
