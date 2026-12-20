from __future__ import annotations

import asyncio
import logging
from typing import TYPE_CHECKING

import pytest
from opentelemetry import baggage, context, trace
from opentelemetry.sdk.trace import ReadableSpan, TracerProvider
from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter
from opentelemetry.trace import SpanKind, StatusCode

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.propagation import current_trace, handling, in_handling, trace_of
from support import session_frames as s
from support.aio import async_test

if TYPE_CHECKING:
    from collections.abc import Callable

OP = "acme.orders.v1.Orders/Create"
TRACE_ID = "0af7651916cd43dd8448eb211c80319c"
SPAN_ID = "b7ad6b7169203331"
TRACEPARENT = f"00-{TRACE_ID}-{SPAN_ID}-01"


class Recorder:
    def __init__(self) -> None:
        self.exporter = InMemorySpanExporter()
        provider = TracerProvider()
        provider.add_span_processor(SimpleSpanProcessor(self.exporter))
        self.tracer = provider.get_tracer("test")

    def spans(self) -> list[ReadableSpan]:
        return list(self.exporter.get_finished_spans())


def sent(**fields: str) -> pb.TraceContext:
    return pb.TraceContext(**fields)


def hex_of(ctx: context.Context) -> str | None:
    span_context = trace.get_current_span(ctx).get_span_context()
    return format(span_context.trace_id, "032x") if span_context.is_valid else None


@async_test
async def test_a_handler_runs_in_a_consumer_span_that_is_a_child_of_the_attempt_span() -> None:
    recorder = Recorder()
    ctx = handling(OP, s.CALL, sent(traceparent=TRACEPARENT), recorder.tracer)

    async def run() -> str:
        return "ok"

    assert await in_handling(ctx, run, lambda _out: None) == "ok"
    [span] = recorder.spans()
    assert span.name == f"ostrel.handle {OP}"
    assert span.kind is SpanKind.CONSUMER
    assert dict(span.attributes or {}) == {
        "rpc.system": "ostrel",
        "ostrel.op": OP,
        "ostrel.call_id": s.CALL,
    }
    assert format(span.context.trace_id, "032x") == TRACE_ID
    assert span.parent is not None
    assert (format(span.parent.span_id, "016x"), span.parent.is_remote) == (SPAN_ID, True)
    assert span.status.status_code is StatusCode.UNSET
    assert span.end_time is not None


@pytest.mark.parametrize(
    "traceparent",
    [
        f"01-{TRACE_ID}-{SPAN_ID}-01",
        f"00-{TRACE_ID.upper()}-{SPAN_ID}-01",
        f"00-{TRACE_ID[:-1]}-{SPAN_ID}-01",
        f"00-{TRACE_ID}-{SPAN_ID}-1",
        f"00-{TRACE_ID}-{SPAN_ID}-01-extra",
        f"00-{'0' * 32}-{SPAN_ID}-01",
        f"00-{TRACE_ID}-{'0' * 16}-01",
        f"00-{TRACE_ID}-{SPAN_ID}-zz",
        f"00-{TRACE_ID}-{SPAN_ID}",
        "garbage",
    ],
)
def test_a_traceparent_that_is_not_the_one_version_the_node_writes_starts_a_trace(
    traceparent: str, caplog: pytest.LogCaptureFixture
) -> None:
    recorder = Recorder()
    with caplog.at_level("DEBUG", logger="ostrel.propagation"):
        ctx = handling(OP, s.CALL, sent(traceparent=traceparent), recorder.tracer)
    started = hex_of(ctx)
    assert started is not None
    assert started != TRACE_ID
    [record] = caplog.records
    assert record.getMessage() == (
        "the invocation's traceparent is not a valid one, so the handler starts a trace "
        f"(call {s.CALL})"
    )


def test_an_invocation_with_no_trace_starts_one_without_a_log(
    caplog: pytest.LogCaptureFixture,
) -> None:
    recorder = Recorder()
    with caplog.at_level("DEBUG", logger="ostrel.propagation"):
        absent = handling(OP, s.CALL, None, recorder.tracer)
        empty = handling(OP, s.CALL, sent(), recorder.tracer)
    assert hex_of(absent) is not None
    assert hex_of(empty) is not None
    assert caplog.records == []


def test_with_no_tracer_provider_the_trace_the_node_named_is_passed_on_as_it_is() -> None:
    ctx = handling(OP, s.CALL, sent(traceparent=TRACEPARENT), trace.NoOpTracer())
    assert hex_of(ctx) == TRACE_ID


def test_with_no_tracer_provider_and_no_trace_there_is_none() -> None:
    assert hex_of(handling(OP, s.CALL, None, trace.NoOpTracer())) is None


def test_the_tracestate_and_flags_the_node_sent_are_the_ones_sent_on() -> None:
    recorder = Recorder()
    ctx = handling(
        OP,
        s.CALL,
        sent(traceparent=f"00-{TRACE_ID}-{SPAN_ID}-00", tracestate="a=1,b=2"),
        recorder.tracer,
    )
    span_context = trace.get_current_span(ctx).get_span_context()
    assert span_context.trace_flags == 0
    assert span_context.trace_state.to_header() == "a=1,b=2"
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.tracestate == "a=1,b=2"
    assert sent_on.traceparent == f"00-{TRACE_ID}-{format(span_context.span_id, '016x')}-00"


def test_a_tracestate_that_does_not_parse_is_left_out() -> None:
    ctx = handling(
        OP, s.CALL, sent(traceparent=TRACEPARENT, tracestate="a=1,b"), trace.NoOpTracer()
    )
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.tracestate == ""


def test_baggage_is_decoded_trimmed_and_what_is_no_member_is_dropped() -> None:
    header = "a=1, b = %20x ,bad key=1,=v,c=%zz,d=%E2%82%AC;prop=1,e=%FF,f"
    ctx = handling(OP, s.CALL, sent(baggage=header), trace.NoOpTracer())
    assert baggage.get_all(ctx) == {"a": "1", "b": " x", "d": "€"}


def test_a_call_made_without_changing_the_baggage_sends_the_text_it_came_in() -> None:
    header = "k=v%2Cw;prop=1,a=1"
    ctx = handling(OP, s.CALL, sent(baggage=header), trace.NoOpTracer())
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.baggage == header


def test_changed_baggage_is_written_again_in_key_order_with_values_percent_encoded() -> None:
    ctx = handling(OP, s.CALL, sent(baggage="a=1"), trace.NoOpTracer())
    ctx = baggage.set_baggage("z", "a b,€", ctx)
    ctx = baggage.set_baggage("m", "~-._", ctx)
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.baggage == "a=1,m=~-._,z=a%20b%2C%E2%82%AC"


def test_a_context_with_neither_span_nor_baggage_sends_no_trace() -> None:
    assert trace_of(context.Context()) is None
    assert current_trace() is None


def test_a_context_with_only_baggage_sends_the_baggage_and_no_traceparent() -> None:
    ctx = baggage.set_baggage("k", "v", context.Context())
    assert trace_of(ctx) == pb.TraceContext(baggage="k=v")


def test_the_current_trace_is_the_one_of_the_context_that_is_current() -> None:
    recorder = Recorder()
    ctx = handling(OP, s.CALL, sent(traceparent=TRACEPARENT), recorder.tracer)
    token = context.attach(ctx)
    try:
        current = current_trace()
    finally:
        context.detach(token)
    assert current == trace_of(ctx)
    assert current is not None
    assert current.traceparent.startswith(f"00-{TRACE_ID}-")


@async_test
async def test_the_handler_runs_with_its_context_current_and_the_context_is_not_left_behind() -> (
    None
):
    recorder = Recorder()
    ctx = handling(OP, s.CALL, sent(traceparent=TRACEPARENT, baggage="k=v"), recorder.tracer)
    seen: list[object] = []

    async def run() -> None:
        seen.extend([hex_of(context.get_current()), baggage.get_all()])

    await in_handling(ctx, run, lambda _out: None)
    assert seen == [TRACE_ID, {"k": "v"}]
    assert hex_of(context.get_current()) is None


@async_test
async def test_a_handler_that_answers_with_a_failure_marks_its_span_with_the_reason_given() -> None:
    recorder = Recorder()
    ctx = handling(OP, s.CALL, None, recorder.tracer)

    async def run() -> str:
        return "declared"

    assert await in_handling(ctx, run, lambda out: f"it was {out}") == "declared"
    [span] = recorder.spans()
    assert span.status.status_code is StatusCode.ERROR
    assert span.status.description == "it was declared"


@async_test
async def test_a_handler_that_raises_ends_its_span_as_one_that_did_not_finish() -> None:
    recorder = Recorder()
    ctx = handling(OP, s.CALL, None, recorder.tracer)

    async def run() -> str:
        raise RuntimeError("boom")

    with pytest.raises(RuntimeError, match="boom"):
        await in_handling(ctx, run, lambda _out: None)
    [span] = recorder.spans()
    assert span.status.status_code is StatusCode.ERROR
    assert span.status.description == "the handler did not finish"
    assert span.end_time is not None


@async_test
async def test_a_handler_that_is_cancelled_ends_its_span_as_one_that_did_not_finish() -> None:
    recorder = Recorder()
    ctx = handling(OP, s.CALL, None, recorder.tracer)
    started, forever = asyncio.Event(), asyncio.Event()

    async def run() -> None:
        started.set()
        await forever.wait()

    task = asyncio.ensure_future(in_handling(ctx, run, lambda _out: None))
    await started.wait()
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    [span] = recorder.spans()
    assert span.status.description == "the handler did not finish"


def test_a_baggage_value_with_a_truncated_percent_escape_is_dropped() -> None:
    ctx = handling(OP, s.CALL, sent(baggage="z=1,k=a%4"), trace.NoOpTracer())
    assert baggage.get_all(ctx) == {"z": "1"}


def forwarded(header: str, change: Callable[[context.Context], context.Context]) -> str:
    ctx = handling(OP, s.CALL, sent(baggage=header), trace.NoOpTracer())
    sent_on = trace_of(change(ctx))
    assert sent_on is not None
    return sent_on.baggage


def test_a_member_added_to_baggage_that_had_properties_keeps_the_properties_of_the_others() -> None:
    assert (
        forwarded("a=1;p=x,b=2;q", lambda ctx: baggage.set_baggage("z", "3", ctx))
        == "a=1;p=x,b=2;q,z=3"
    )


def test_a_member_whose_value_changed_loses_its_properties_and_the_others_keep_theirs() -> None:
    assert forwarded("a=1;p=x,b=2;q", lambda ctx: baggage.set_baggage("a", "9", ctx)) == "a=9,b=2;q"


def test_a_member_that_was_removed_takes_its_properties_with_it() -> None:
    assert forwarded("a=1;p=x,b=2;q", lambda ctx: baggage.remove_baggage("a", ctx)) == "b=2;q"


def test_the_properties_of_a_member_are_trimmed_and_empty_properties_are_none() -> None:
    assert (
        forwarded("a=1 ; p=x ,b=2;", lambda ctx: baggage.set_baggage("z", "3", ctx))
        == "a=1;p=x,b=2,z=3"
    )


def test_of_a_key_given_twice_the_last_member_wins_with_its_own_properties() -> None:
    change = lambda ctx: baggage.set_baggage("z", "3", ctx)  # noqa: E731
    assert forwarded("a=1;p,a=2;q", change) == "a=2;q,z=3"
    assert forwarded("a=1;p,a=2", change) == "a=2,z=3"


def test_baggage_the_caller_sets_itself_has_no_properties() -> None:
    ctx = baggage.set_baggage("k", "v", context.Context())
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.baggage == "k=v"


def members(count: int, *, from_: int = 1) -> list[str]:
    return [f"k{n}=v" for n in range(from_, from_ + count)]


def tracestate_sent_on(header: str) -> str:
    ctx = handling(OP, s.CALL, sent(traceparent=TRACEPARENT, tracestate=header), trace.NoOpTracer())
    sent_on = trace_of(ctx)
    assert sent_on is not None
    return sent_on.tracestate


def test_a_tracestate_with_any_member_that_is_no_member_is_empty_not_partial() -> None:
    assert tracestate_sent_on("a=1,b") == ""
    assert tracestate_sent_on("a=1,B=2") == ""
    assert tracestate_sent_on("b,a=1") == ""
    assert tracestate_sent_on("a=1, b=2 ,,c=3,") == "a=1,b=2,c=3"


def test_a_tracestate_member_may_have_spaces_and_tabs_around_it_and_empty_ones_are_skipped() -> (
    None
):
    assert tracestate_sent_on(" a=1 ,\tb=2\t, ,") == "a=1,b=2"


def test_a_tracestate_value_may_hold_a_space_and_leading_equals_signs_are_not_it() -> None:
    assert tracestate_sent_on("a=x y,b==2") == "a=x y,b=2"


def test_a_valid_tracestate_is_sent_on_as_the_text_it_came_in() -> None:
    header = "rojo=00f067aa0ba902b7,congo=t61rcWkgMzE,vendor@tenant=1"
    assert tracestate_sent_on(header) == header


def test_the_span_context_is_kept_when_the_tracestate_is_not_valid() -> None:
    ctx = handling(
        OP, s.CALL, sent(traceparent=TRACEPARENT, tracestate="a=1,b"), trace.NoOpTracer()
    )
    assert hex_of(ctx) == TRACE_ID


@pytest.mark.parametrize(
    "key",
    [
        "A",
        "a b",
        "-a",
        "a" * 257,
        "a@b@c",
        "a@" + "b" * 14,
        "a@-b",
        "é",
    ],
)
def test_a_tracestate_key_the_rust_sdk_refuses_empties_the_tracestate(key: str) -> None:
    assert tracestate_sent_on(f"x=1,{key}=2") == ""


def test_a_tracestate_value_of_more_than_two_hundred_fifty_six_bytes_empties_it() -> None:
    assert tracestate_sent_on("a=" + "v" * 256) == "a=" + "v" * 256
    assert tracestate_sent_on("a=" + "v" * 257) == ""
    assert tracestate_sent_on("a=" + "\u00e9" * 129) == ""


def test_a_value_with_an_equals_sign_inside_it_empties_the_tracestate() -> None:
    assert tracestate_sent_on("a=1=2") == ""


def test_the_tracestate_of_an_invalid_traceparent_is_never_read(
    caplog: pytest.LogCaptureFixture,
) -> None:
    with caplog.at_level(logging.DEBUG, logger="ostrel.propagation"):
        ctx = handling(
            OP, s.CALL, sent(traceparent="garbage", tracestate="a=1"), trace.NoOpTracer()
        )
    assert trace_of(ctx) is None
    assert [record.getMessage() for record in caplog.records if s.CALL in record.getMessage()] == [
        (
            "the invocation's traceparent is not a valid one, so the handler starts a trace "
            f"(call {s.CALL})"
        )
    ]


def test_the_properties_of_a_member_are_kept_as_they_came_and_a_key_is_not_decoded() -> None:
    header = "a=1;x=y;z,b%20c=2;p"
    assert forwarded(header, lambda ctx: baggage.set_baggage("zz", "3", ctx)) == (
        "a=1;x=y;z,b%20c=2;p,zz=3"
    )


def test_a_header_with_members_rust_drops_and_odd_blanks_goes_out_as_it_came() -> None:
    header = "user=ana%2fmaria;prop=1;other,tier=gold ;p,nonsense,,k=%zz"
    assert forwarded(header, lambda ctx: ctx) == header


def test_a_key_that_is_not_a_token_is_not_sent_and_does_not_make_the_baggage_changed() -> None:
    assert forwarded("a=1;p", lambda ctx: baggage.set_baggage("bad key", "v", ctx)) == "a=1;p"
    ctx = baggage.set_baggage("bad key", "v", baggage.set_baggage("k", "v", context.Context()))
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.baggage == "k=v"
    assert trace_of(baggage.set_baggage("bad key", "v", context.Context())) is None


def test_a_value_that_is_not_text_is_sent_as_its_text() -> None:
    ctx = baggage.set_baggage("n", 5, context.Context())
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.baggage == "n=5"


def test_a_member_given_back_its_received_value_keeps_its_received_properties() -> None:
    def change(ctx: context.Context) -> context.Context:
        ctx = baggage.set_baggage("a", "9", ctx)
        return baggage.set_baggage("a", "1", ctx)

    assert forwarded("a=1;p,b=2", lambda ctx: baggage.set_baggage("z", "3", change(ctx))) == (
        "a=1;p,b=2,z=3"
    )


def test_only_the_first_thirty_two_pieces_are_read_and_the_rest_is_not_checked() -> None:
    assert tracestate_sent_on(",".join([*members(32), "bad member"])) == ",".join(members(32))
    assert tracestate_sent_on(",".join(members(33))) == ",".join(members(32))
    assert tracestate_sent_on(",".join([*members(31), "bad"])) == ""


def test_the_thirty_two_are_pieces_and_empty_ones_count_before_they_are_skipped() -> None:
    assert tracestate_sent_on("a=1" + "," * 32 + "bad") == "a=1"
    assert tracestate_sent_on("a=1" + "," * 31 + "bad") == ""
    assert tracestate_sent_on("a=1" + "," * 30 + ",b=2,c=3") == "a=1,b=2"
    assert tracestate_sent_on("a=1" + "," * 31 + ",b=2") == "a=1"
    assert tracestate_sent_on("a=1,,,,b=2") == "a=1,b=2"


def test_a_trailing_comma_is_no_piece_but_a_lone_comma_is_an_empty_one() -> None:
    assert tracestate_sent_on("a=1,") == "a=1"
    assert tracestate_sent_on("a=1,,") == "a=1"
    assert tracestate_sent_on(",") == ""
    assert tracestate_sent_on("," * 31 + "a=1,bad") == "a=1"
    assert tracestate_sent_on("," * 30 + "a=1,bad") == ""


@pytest.mark.parametrize(
    ("header", "wire"),
    [
        ("a==b", "a=b"),
        ("a===", "a="),
        ("a=", "a="),
        ("=1", "=1"),
        ("a=1,a=2", "a=1,a=2"),
        ("a=x y", "a=x y"),
        ("a=\u00e9", "a=\u00e9"),
        ("a=x\x01y", "a=x\x01y"),
        ("1a=v", "1a=v"),
        ("a@0=1", "a@0=1"),
        (" a=1 , b=2 ", "a=1,b=2"),
    ],
)
def test_what_the_rust_sdk_keeps_goes_on_the_wire_as_it_would_from_the_rust_sdk(
    header: str, wire: str
) -> None:
    assert tracestate_sent_on(header) == wire


@pytest.mark.parametrize("header", ["a =1", "a=1,a =2", "a =1,b=2"])
def test_a_key_with_a_blank_inside_the_piece_is_no_key_and_empties_the_tracestate(
    header: str,
) -> None:
    assert tracestate_sent_on(header) == ""
    ctx = handling(OP, s.CALL, sent(traceparent=TRACEPARENT, tracestate=header), trace.NoOpTracer())
    assert hex_of(ctx) == TRACE_ID


def test_a_key_may_be_empty_and_has_at_most_two_hundred_fifty_six_bytes() -> None:
    assert tracestate_sent_on("=v") == "=v"
    assert tracestate_sent_on("a" * 256 + "=1") == "a" * 256 + "=1"
    assert tracestate_sent_on("a" * 257 + "=1") == ""


@pytest.mark.parametrize("key", ["a@b", "a@" + "b" * 13, "tenant@vendor", "0@v", "a-_*/0"])
def test_a_tracestate_key_the_rust_sdk_accepts_is_kept(key: str) -> None:
    assert tracestate_sent_on(f"{key}=1") == f"{key}=1"


@pytest.mark.parametrize(
    ("header", "held"),
    [
        ("a=1,a=2", "a=1"),
        ("=1", ""),
        ("a=", ""),
        ("a=\u00e9", ""),
        ("a=x\x01y", ""),
        ("1a=v", ""),
        ("a@0=1", ""),
        ("x=1,a=,y=2", "x=1,y=2"),
        ("x=1,a=2", "x=1,a=2"),
    ],
)
def test_what_the_tracestate_object_of_python_cannot_hold_is_left_out_of_it_only(
    header: str, held: str
) -> None:
    ctx = handling(OP, s.CALL, sent(traceparent=TRACEPARENT, tracestate=header), trace.NoOpTracer())
    assert trace.get_current_span(ctx).get_span_context().trace_state.to_header() == held


def test_a_tracestate_the_handler_changed_is_sent_as_the_object_has_it() -> None:
    ctx = handling(
        OP, s.CALL, sent(traceparent=TRACEPARENT, tracestate="a=1,a=2"), trace.NoOpTracer()
    )
    span_context = trace.get_current_span(ctx).get_span_context()
    changed = trace.NonRecordingSpan(
        trace.SpanContext(
            span_context.trace_id,
            span_context.span_id,
            is_remote=True,
            trace_flags=span_context.trace_flags,
            trace_state=span_context.trace_state.add("b", "2"),
        )
    )
    sent_on = trace_of(trace.set_span_in_context(changed, ctx))
    assert sent_on is not None
    assert sent_on.tracestate == "b=2,a=1"


def test_the_baggage_api_of_python_holds_a_key_that_is_no_token_until_it_is_encoded() -> None:
    ctx = baggage.set_baggage("bad key", "v", baggage.set_baggage("k", "v", context.Context()))

    assert baggage.get_baggage("bad key", ctx) == "v"
    sent_on = trace_of(ctx)
    assert sent_on is not None
    assert sent_on.baggage == "k=v"


def test_a_baggage_of_more_than_sixty_four_members_is_sent_whole_where_rust_holds_sixty_four() -> (
    None
):
    ctx = context.Context()
    for number in range(70):
        ctx = baggage.set_baggage(f"k{number:02}", "v", ctx)

    sent_on = trace_of(ctx)

    assert sent_on is not None
    assert len(sent_on.baggage.split(",")) == 70
