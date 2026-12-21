"""The client a caller reaches Ostrel through: calls made over one gateway and its access tokens."""

from __future__ import annotations

import ssl
from dataclasses import dataclass, field, replace
from typing import TYPE_CHECKING, Any, Generic, TypeVar, Unpack

from google.protobuf.message import Message

from ostrel import waits
from ostrel.backoff import ReconnectBackoff
from ostrel.call import CallOptions, call_id, cancel_reason, prepare, timeout_of
from ostrel.conversation import (
    Accepted,
    Branch,
    Completed,
    Decided,
    Progress,
    StreamBroke,
)
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import Following, Gateway, RpcFailed
from ostrel.handle import Branches, CallHandle, Collected, collected_of, whole_microseconds
from ostrel.ops import ChannelOp, Op, RequestStreamOp, StreamRequestOp, result_of
from ostrel.outcome import (
    CallFailed,
    Completion,
    Interruption,
    ProtocolBroken,
    ProtocolViolation,
    RpcCode,
    ServerFrameKind,
    Violation,
)
from ostrel.pool import AuthorityReloader, Pool
from ostrel.propagation import CallSpan, current_trace
from ostrel.responder.serve import Serve
from ostrel.streaming import BidiStream, ClientStream, ServerStream, streaming_call
from ostrel.timing import Elapsed, Moment, Time
from ostrel.token import ClientTokens, TokenError
from ostrel.token_http import token_source
from ostrel.transport import Target

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from ostrel.call import Call
    from ostrel.config import Config
    from ostrel.conversation import Conversation
    from ostrel.responder.handlers import Handlers
    from ostrel.snapshot import CallSnapshot

Req = TypeVar("Req", bound=Message)
Resp = TypeVar("Resp", bound=Message)
SUBMISSIONS = 4
"""How many times a call that can be recognised is submitted in all."""

RESUBMISSION_WINDOW = 60.0
"""How long after its first submission a call that can be recognised may still be submitted."""


@dataclass(frozen=True)
class _Finished:
    """A call that had ended when its stream was joined."""

    outcome: Completion
    branches: list[pb.BranchResult] = field(default_factory=list)


class Attachment(Generic[Resp]):
    """What a caller that joined a call holds: the handle it waits on, or how the call had ended."""

    def __init__(
        self,
        op: Op[Any, Resp, Any],
        handle: CallHandle[Resp] | None,
        completion: Completion | None,
    ) -> None:
        self._op = op
        self.handle = handle
        """The handle of a call that is running, or None."""
        self.completion = completion
        """How the call had already ended, or None."""

    async def result(self, on_progress: Callable[[Progress], None] | None = None) -> Resp:
        """The response of the call, or the exception it ended with."""
        if self.handle is not None:
            return await self.handle.result(on_progress)
        assert self.completion is not None  # noqa: S101
        return result_of(self._op, self.completion)


def _broke_before_acceptance(failure: CallFailed) -> bool:
    """Whether a node may have admitted the call without telling the caller, in a way another
    submission may not meet again: a stream that closed or moved, or an rpc a later try may pass."""
    cause = None if failure.interruption is None else failure.interruption.break_before_accepted
    if cause is None or cause.is_silent:
        return False
    return cause.code is None or cause.code is RpcCode.UNAVAILABLE


@dataclass
class _MayHaveBeenWritten:
    yes: bool = False


def _is_never_written(failure: CallFailed) -> bool:
    cause = None if failure.interruption is None else failure.interruption.break_before_accepted
    return cause is not None and cause.is_never_written


def _is_no_answer(failure: CallFailed) -> bool:
    cause = None if failure.interruption is None else failure.interruption.break_before_accepted
    return cause is not None and cause.is_no_node_answered


def _never_written(failure: CallFailed) -> bool:
    """Whether the SDK had no token to write the submission with, so it never reached a node."""
    return failure.interruption is not None and failure.interruption.is_unauthenticated


def _before_accepted(frame: ServerFrameKind) -> CallFailed:
    return CallFailed.interrupted(
        Interruption.protocol(ProtocolViolation(Violation.BEFORE_ACCEPTED, frame.value))
    )


class Ostrel:
    """The client a caller reaches Ostrel through."""

    def __init__(
        self, gateway: Gateway, *, closing: Callable[[], Awaitable[None]] | None = None
    ) -> None:
        self._gateway = gateway
        self._closing = closing

    @classmethod
    async def connect(
        cls,
        config: Config,
        *,
        time: Time | None = None,
        backoff: ReconnectBackoff | None = None,
    ) -> Ostrel:
        """A client over `config`, holding its first access token: a credential the token endpoint
        refuses, or a certificate authority that cannot be used, is known here and not at the
        first call."""
        time = time or Time.runtime()
        context = ssl.create_default_context() if config.endpoint.is_tls else None
        target = Target(config.endpoint.host, config.endpoint.port, tls=context)
        pool = Pool(target, time=time, connect_timeout=config.bounds.connect)
        reloader = None
        if config.certificate_authority is not None and config.endpoint.is_tls:
            reloader = await AuthorityReloader.start(
                config.certificate_authority, time, trust=pool.trust
            )
        tokens = ClientTokens(
            config.credentials,
            token_source(config.token_endpoint, pool.tls, time),
            time,
            token_endpoint=config.token_endpoint,
        )
        gateway = Gateway(pool, tokens, time, config.bounds, backoff or ReconnectBackoff.uniform())

        async def close() -> None:
            if reloader is not None:
                await reloader.aclose()
            await pool.aclose()

        try:
            await gateway.authenticate()
        except TokenError:
            await close()
            raise
        return cls(gateway, closing=close)

    def serve(self, handlers: Handlers) -> Serve:
        """A responder of `handlers`, which serves them once it is told how and runs. It needs a
        group and a capacity; everything else narrows what a node sends it."""
        return Serve(self._gateway, handlers)

    async def aclose(self) -> None:
        """Closes the connection to the gateway; the calls still on it are broken."""
        if self._closing is not None:
            await self._closing()

    async def __aenter__(self) -> Ostrel:
        return self

    async def __aexit__(self, *_exit: object) -> None:
        await self.aclose()

    async def call(
        self, op: Op[Any, Resp, Any], request: Message, **options: Unpack[CallOptions]
    ) -> Resp:
        """Submits the call and waits for how it ends, re-attaching through whatever breaks."""
        started = await self._started(op, request, options, Following.RESULT)
        return await started.result()

    async def start(
        self,
        op: Op[Any, Resp, Any],
        request: Message,
        **options: Unpack[CallOptions],
    ) -> CallHandle[Resp]:
        """Submits the call and answers once Ostrel accepted it, or raises how it ended before."""
        return await self._started(op, request, options, Following.RESULT)

    async def branches(
        self,
        op: Op[Any, Resp, Any],
        request: Message,
        **options: Unpack[CallOptions],
    ) -> Branches[Resp]:
        """Submits a call of an op that dispatches to every group and answers its branches."""
        started = await self._started(op, request, options, Following.BRANCHES)
        return started.into_branches()

    async def collect(
        self,
        op: Op[Any, Resp, Any],
        request: Message,
        **options: Unpack[CallOptions],
    ) -> Collected[Resp]:
        """Submits a Broadcast and waits for it to be decided, with every branch of it."""
        try:
            branches = await self.branches(op, request, **options)
        except CallFailed as failure:
            return Collected(op, failure, [])
        return await branches.collect(options.get("on_progress"))

    def request_stream(
        self,
        op: RequestStreamOp[Any, Resp, Any],
        request: Message,
        **options: Unpack[CallOptions],
    ) -> ServerStream[Resp]:
        """A request-stream of `request`, read as its items. The call opens on the first use of the
        stream, is sent once and is never recovered."""
        call = streaming_call(op, "request_stream", request, options, self._gateway.now())
        return ServerStream(self._gateway, op, call)

    def stream_request(
        self,
        op: StreamRequestOp[Req, Resp, Any],
        *,
        first: Req | None = None,
        **options: Unpack[CallOptions],
    ) -> ClientStream[Req, Resp]:
        """A stream-request, whose items the caller sends, `first` of them in the header of the
        call. The call opens on the first use of the stream, is sent once and is never
        recovered."""
        call = streaming_call(op, "stream_request", first, options, self._gateway.now())
        return ClientStream(self._gateway, op, call)

    def channel(
        self,
        op: ChannelOp[Req, Resp, Any],
        *,
        first: Req | None = None,
        **options: Unpack[CallOptions],
    ) -> BidiStream[Req, Resp]:
        """A channel, whose items go both ways, `first` of the caller's in the header of the call.
        The call opens on the first use of the stream, is sent once and is never recovered."""
        call = streaming_call(op, "channel", first, options, self._gateway.now())
        return BidiStream(self._gateway, op, call)

    async def attach(
        self,
        op: Op[Any, Resp, Any],
        id_of_call: str,
        *,
        expecting: bool = True,
        **options: Unpack[CallOptions],
    ) -> Attachment[Resp]:
        """Joins a call another stream or process started, which must be a call of `op` unless
        `expecting` is false and any call will do."""
        joined = await self._attached(op, id_of_call, Following.RESULT, expecting, options)
        if isinstance(joined, _Finished):
            return Attachment(op, None, joined.outcome)
        return Attachment(op, joined, None)

    async def attach_branches(
        self,
        op: Op[Any, Resp, Any],
        id_of_call: str,
        *,
        expecting: bool = True,
        **options: Unpack[CallOptions],
    ) -> Branches[Resp] | Collected[Resp]:
        """Joins a Broadcast: its branches while it runs, or how it had ended with every one."""
        joined = await self._attached(op, id_of_call, Following.BRANCHES, expecting, options)
        if isinstance(joined, _Finished):
            return collected_of(op, joined.outcome, joined.branches)
        return joined.into_branches()

    async def cancel(self, id_of_call: str, reason: str = "") -> CallSnapshot:
        """Asks Ostrel to stop the call for every party waiting on it."""
        request = pb.CancelRequest(call_id=call_id(id_of_call), reason=cancel_reason(reason))
        return await self._gateway.cancel(request)

    async def cancel_by_key(
        self, op: Op[Any, Any, Any], key: str, reason: str = ""
    ) -> CallSnapshot:
        """Asks Ostrel to stop the call `key` names for `op`, in the scope of the caller.

        NOT_FOUND says that no call this caller may cancel holds the key now, which is not a
        statement about whether a call ever existed.
        """
        request = pb.CancelRequest(
            key=pb.KeySelector(op=op.id, idempotency_key=key), reason=cancel_reason(reason)
        )
        return await self._gateway.cancel(request)

    async def call_status(self, id_of_call: str, *, include_result: bool = False) -> CallSnapshot:
        """Where the call stands, without waiting on it."""
        request = pb.GetCallRequest(call_id=call_id(id_of_call), include_result=include_result)
        return await self._gateway.call_status(request)

    async def _attached(
        self,
        op: Op[Any, Resp, Any],
        id_of_call: str,
        following: Following,
        expecting: bool,  # noqa: FBT001
        options: CallOptions,
    ) -> CallHandle[Resp] | _Finished:
        identified = call_id(id_of_call)
        timeout = timeout_of(options["timeout"]) if "timeout" in options else None
        header = pb.AttachHeader(call_id=identified, expected_op=op.id if expecting else "")
        trace = current_trace()
        if trace is not None:
            header.trace.CopyFrom(trace)
        if timeout is not None:
            micros = whole_microseconds(timeout)
            assert micros is not None  # noqa: S101
            header.timeout.seconds, header.timeout.nanos = divmod(micros * 1000, 1_000_000_000)
        try:
            stream = await self._gateway.attach(header, following)
        except RpcFailed as failed:
            raise CallFailed.interrupted(failed.on_attach()) from failed
        return await self._joined(op, stream, identified, options.get("on_progress"))

    async def _started(
        self, op: Op[Any, Resp, Any], request: Message, options: CallOptions, following: Following
    ) -> CallHandle[Resp]:
        return await self.submit(
            op, prepare(op, request, options, self._gateway.now()), following, options
        )

    async def submit(
        self,
        op: Op[Any, Resp, Any],
        call: Call,
        following: Following = Following.RESULT,
        options: CallOptions | None = None,
    ) -> CallHandle[Resp]:
        """Submits a call a program assembled itself, which is how a call is made where no stub
        marks the op: the call says whether it may be submitted again."""
        observer = (options or {}).get("on_progress")
        span = CallSpan(op.id)
        trace = span.trace()
        call = replace(call, trace=trace)
        try:
            if call.is_keyed:
                handle = await self._start_keyed(op, call, following, observer)
            else:
                handle = await self._submit(op, call, following, observer)
        except CallFailed as failure:
            span.failed(f"the call failed with {failure.code.name}")
            raise
        finally:
            span.end()
        span.accepted(handle.call_id)
        return handle.tracing(trace)

    async def _open(self, call: Call, following: Following) -> Conversation:
        try:
            return await self._gateway.invoke(call.header(), following)
        except RpcFailed as failed:
            raise CallFailed.interrupted(failed.before_accepted()) from failed

    async def _submit(
        self,
        op: Op[Any, Resp, Any],
        call: Call,
        following: Following,
        observer: Callable[[Progress], None] | None,
    ) -> CallHandle[Resp]:
        stream = await self._open(call, following)
        return await self._submitted(op, stream, observer)

    async def _submit_within(
        self,
        op: Op[Any, Resp, Any],
        call: Call,
        following: Following,
        window: float | None,
        observer: Callable[[Progress], None] | None,
    ) -> tuple[CallHandle[Resp] | CallFailed, int | None] | None:
        """One submission, given up on opening its stream when `window` is over."""
        try:
            if window is None:
                stream = await self._open(call, following)
            else:
                stream = await self._gateway.time.timeout(
                    waits.RESUBMISSION_WINDOW, window, self._open(call, following)
                )
        except Elapsed:
            return None
        except CallFailed as failure:
            return failure, None
        try:
            return await self._submitted(op, stream, observer), stream.generation
        except CallFailed as failure:
            return failure, stream.generation

    async def _start_keyed(
        self,
        op: Op[Any, Resp, Any],
        call: Call,
        following: Following,
        observer: Callable[[Progress], None] | None,
    ) -> CallHandle[Resp]:
        """Submits a call the node can recognise again while it broke before acceptance and the
        window of resubmission is open. Every bound is measured on the monotonic clock from the
        first submission."""
        written = _MayHaveBeenWritten()
        try:
            return await self._submit_keyed(op, call, following, observer, written)
        except CallFailed as failure:
            raise (failure.without_proof_of_nothing_written() if written.yes else failure) from None

    async def _submit_keyed(
        self,
        op: Op[Any, Resp, Any],
        call: Call,
        following: Following,
        observer: Callable[[Progress], None] | None,
        written: _MayHaveBeenWritten,
    ) -> CallHandle[Resp]:
        time = self._gateway.time
        started = time.now()
        deadline = None if call.timeout is None else started + call.timeout
        window_closes = started + RESUBMISSION_WINDOW
        failures = 0
        last_break: CallFailed | None = None
        while True:
            attempt, left = self._attempt_of(call, deadline, failures)
            window = max(window_closes - time.now(), 0.0) if failures > 0 else None
            submitted = await self._submit_bounded(
                op, (attempt, following), (left, window), observer
            )
            if submitted is None:
                written.yes = True
                raise last_break or CallFailed.interrupted(Interruption.deadline_passed())
            answered, generation = submitted
            failures += 1
            if not isinstance(answered, CallFailed):
                return answered
            if failures >= SUBMISSIONS or not _broke_before_acceptance(answered):
                if _never_written(answered):
                    raise last_break or answered
                raise answered
            written.yes = written.yes or not _is_never_written(answered)
            if not _is_no_answer(answered):
                await self._gateway.abandon(generation)
            await self._wait_between(failures, deadline, window_closes)
            last_break = answered
            if time.now() >= window_closes:
                raise answered

    def _attempt_of(
        self, call: Call, deadline: Moment | None, failures: int
    ) -> tuple[Call, float | None]:
        """The call to submit now, given only the time that is left of its timeout after a break."""
        if deadline is None:
            return call, None
        micros = whole_microseconds(max(deadline - self._gateway.time.now(), 0.0))
        if micros is None:
            raise CallFailed.interrupted(Interruption.deadline_passed())
        left = micros / 1_000_000
        return (call.with_timeout(left) if failures > 0 else call), left

    async def _submit_bounded(
        self,
        op: Op[Any, Resp, Any],
        sent: tuple[Call, Following],
        bounds: tuple[float | None, float | None],
        observer: Callable[[Progress], None] | None,
    ) -> tuple[CallHandle[Resp] | CallFailed, int | None] | None:
        (attempt, following), (left, window) = sent, bounds
        submitting = self._submit_within(op, attempt, following, window, observer)
        if left is None:
            return await submitting
        try:
            return await self._gateway.time.timeout(waits.CALL_DEADLINE, left, submitting)
        except Elapsed:
            raise CallFailed.interrupted(Interruption.deadline_passed()) from None

    async def _wait_between(
        self, failures: int, deadline: Moment | None, window_closes: Moment
    ) -> None:
        """Waits out the backoff before the next submission, no longer than the bounds allow."""
        time = self._gateway.time
        wait = self._gateway.backoff.after(failures)
        ends = window_closes if deadline is None else min(deadline, window_closes)
        if time.now() + wait >= ends:
            await time.sleep_until(waits.RESUBMISSION_BACKOFF, ends)
        else:
            await time.sleep(waits.RESUBMISSION_BACKOFF, wait)
        if deadline is not None and time.now() >= deadline:
            raise CallFailed.interrupted(Interruption.deadline_passed())

    async def _submitted(
        self,
        op: Op[Any, Resp, Any],
        stream: Conversation,
        observer: Callable[[Progress], None] | None,
    ) -> CallHandle[Resp]:
        joined = await self._joined(op, stream, None, observer)
        assert isinstance(joined, CallHandle)  # noqa: S101
        return joined

    async def _joined(
        self,
        op: Op[Any, Resp, Any],
        stream: Conversation,
        joining: str | None,
        observer: Callable[[Progress], None] | None,
    ) -> CallHandle[Resp] | _Finished:
        """Reads the first frame of a stream that was to join a call: the accepted call, or how
        the call had already ended."""
        try:
            read = await stream.read()
        except StreamBroke as broken:
            await stream.aclose()
            raise CallFailed.interrupted(Interruption.before_accepted(broken.broken)) from broken
        except ProtocolBroken as broken:
            await stream.aclose()
            raise CallFailed.interrupted(Interruption.protocol(broken.violation)) from broken
        try:
            return self._handle_of(op, stream, joining, read, observer)
        except CallFailed:
            await stream.aclose()
            raise

    def _handle_of(
        self,
        op: Op[Any, Resp, Any],
        stream: Conversation,
        joining: str | None,
        read: object,
        observer: Callable[[Progress], None] | None,
    ) -> CallHandle[Resp] | _Finished:
        if isinstance(read, Accepted):
            if joining is not None and joining != read.call.call_id:
                violation = ProtocolViolation(Violation.ATTACHED_ANOTHER_CALL, read.call.call_id)
                raise CallFailed.interrupted(Interruption.protocol(violation))
            return CallHandle(op, self._gateway, read.call, stream, observer)
        if isinstance(read, Completed | Decided):
            if isinstance(read.completion, CallFailed) and joining is None:
                raise read.completion
            if joining is None:
                violation = ProtocolViolation(Violation.COMPLETED_BEFORE_ACCEPTED)
                raise CallFailed.interrupted(Interruption.protocol(violation))
            return _Finished(read.completion, read.branches if isinstance(read, Decided) else [])
        if isinstance(read, Branch):
            raise _before_accepted(ServerFrameKind.BRANCH)
        raise _before_accepted(ServerFrameKind.PROGRESS)
