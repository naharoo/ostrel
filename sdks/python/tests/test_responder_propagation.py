from __future__ import annotations

import asyncio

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
