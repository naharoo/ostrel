"""A call Ostrel accepted: waited on through whatever breaks, cancelled, or left."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, Generic, TypeVar

from google.protobuf.message import Message

from ostrel import waits
from ostrel.call import cancel_reason
from ostrel.conversation import (
    Accepted,
    Branch,
    Completed,
    Conversation,
    Progress,
    StreamBroke,
)
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import Following, RpcFailed
from ostrel.ops import Op, result_of
from ostrel.outcome import (
    CallFailed,
    Completion,
    Interruption,
    ProtocolBroken,
    ProtocolViolation,
    ServerFrameKind,
    StreamBreak,
    Violation,
    completion_of_final,
)
from ostrel.timing import Elapsed

if TYPE_CHECKING:
    from collections.abc import Callable

    from ostrel.conversation import AcceptedCall
    from ostrel.gateway_rpcs import Gateway
    from ostrel.snapshot import CallSnapshot

Resp = TypeVar("Resp", bound=Message)
_MICROSECONDS = 1_000_000


def whole_microseconds(seconds: float) -> int | None:
    """`seconds` in whole microseconds, the unit of every time on the wire, or None below one."""
    micros = round(seconds * _MICROSECONDS)
    return micros if micros > 0 else None


def remaining(deadline: float, now: float) -> float | None:
    """What is left of `deadline` at `now`, or None once it has passed."""
    left = deadline - now
    return left if left > 0 else None


@dataclass
class _Stream:
    conversation: Conversation
    accepted: bool


@dataclass(frozen=True)
class _Branch:
    frame: pb.BranchResult


@dataclass(frozen=True)
class _Decided:
    completion: Completion
    listed: list[pb.BranchResult]


@dataclass(frozen=True)
class _Over:
    completion: Completion


class _Again(Exception):  # noqa: N818
    """A re-attach no node answered, or one a later try may pass."""


class _Never(Exception):  # noqa: N818
    """A re-attach that cannot be tried again, with how the call ended."""

    def __init__(self, interruption: Interruption) -> None:
        super().__init__(interruption.message)
        self.interruption = interruption


def _failed(interruption: Interruption) -> CallFailed:
    return CallFailed.interrupted(interruption)


def _violated(violation: Violation, subject: str = "") -> CallFailed:
    return _failed(Interruption.protocol(ProtocolViolation(violation, subject)))


class _Waiting:
    """A call Ostrel accepted, followed through the streams of it."""

    def __init__(
        self,
        gateway: Gateway,
        call: AcceptedCall,
        stream: _Stream,
        following: Following,
        on_progress: Callable[[Progress], None] | None,
    ) -> None:
        self.gateway = gateway
        self.call = call
        self._open: _Stream | None = stream
        self.following = following
        self.streams = 1
        self._failures = 0
        self._last_reported: Progress | None = None
        self._observer = on_progress
        self.trace: pb.TraceContext | None = None

    async def next(self, observer: Callable[[Progress], None] | None) -> _Branch | _Decided | _Over:
        """The next branch or the decision of the call, re-attaching through whatever breaks."""
        while True:
            if self._open is not None:
                try:
                    return await self._follow(self._open, observer or self._observer)
                except ProtocolBroken as broken:
                    return _Over(_failed(Interruption.protocol(broken.violation)))
                except StreamBroke:
                    await self._open.conversation.aclose()
                    self._open = None
            self._failures += 1
            try:
                self._open = await self._re_attach()
            except _Again:
                continue
            except _Never as never:
                return _Over(_failed(never.interruption))
            self.streams += 1

    async def _follow(
        self, stream: _Stream, observer: Callable[[Progress], None] | None
    ) -> _Branch | _Decided:
        while True:
            read = await stream.conversation.read()
            if isinstance(read, Progress):
                if read != self._last_reported:
                    self._last_reported = read
                    if observer is not None:
                        observer(read)
            elif isinstance(read, Accepted):
                if stream.accepted:
                    raise ProtocolBroken(ProtocolViolation(Violation.ACCEPTED_TWICE))
                if read.call.call_id != self.call.call_id:
                    raise ProtocolBroken(
                        ProtocolViolation(Violation.ATTACHED_ANOTHER_CALL, read.call.call_id)
                    )
                stream.accepted = True
            elif isinstance(read, Branch):
                return _Branch(read.frame)
            elif isinstance(read, Completed):
                return _Decided(read.completion, [])
            else:
                return _Decided(read.completion, read.branches)

    def _left(self) -> int:
        left = remaining(self.call.deadline, self.gateway.now())
        micros = None if left is None else whole_microseconds(left)
        if micros is None:
            raise _Never(Interruption.deadline_passed())
        return micros

    async def _re_attach(self) -> _Stream:
        """Opens a new stream after the wait the backoff drew. Nothing is submitted again."""
        left = self._left() / _MICROSECONDS
        drawn = min(self.gateway.backoff.after(self._failures), left)
        await self.gateway.time.sleep(waits.REATTACH_BACKOFF, drawn)
        micros = self._left()
        header = pb.AttachHeader(call_id=self.call.call_id)
        if self.trace is not None:
            header.trace.CopyFrom(self.trace)
        header.timeout.seconds, header.timeout.nanos = divmod(micros * 1000, 1_000_000_000)
        try:
            conversation = await self.gateway.time.timeout(
                waits.REATTACH_DEADLINE, micros / _MICROSECONDS, self._attempt(header)
            )
        except Elapsed:
            raise _Never(Interruption.deadline_passed()) from None
        except RpcFailed as failed:
            raise retry_of(failed) from failed
        return _Stream(conversation, accepted=False)

    async def _attempt(self, header: pb.AttachHeader) -> Conversation:
        await self.gateway.hold_token()
        return await self.gateway.attach(header, self.following, bound=self.gateway.bounds.attempt)

    async def detach(self) -> None:
        if self._open is not None:
            await self._open.conversation.detach()

    async def aclose(self) -> None:
        if self._open is not None:
            await self._open.conversation.aclose()


def retry_of(failed: RpcFailed) -> _Again | _Never:
    """Whether a re-attach that did not open a stream is worth another one."""
    if failed.no_node_answered:
        return _Again()
    if failed.refusal is not None:
        code, message = failed.refusal
        if code.is_transient:
            return _Again()
        return _Never(Interruption.reattach(StreamBreak.rpc(code, message)))
    if failed.token_error is not None:
        return _Never(Interruption.attach_unauthenticated(failed.token_error))
    assert failed.violation is not None  # noqa: S101
    return _Never(Interruption.protocol(failed.violation))


def _cancel_request(call_id: str, reason: str) -> pb.CancelRequest:
    return pb.CancelRequest(call_id=call_id, reason=cancel_reason(reason))


class CallHandle(Generic[Resp]):
    """A call Ostrel accepted. Waiting on it re-attaches through whatever breaks, transparently,
    for as long as the call's own deadline leaves room."""

    def __init__(
        self,
        op: Op[Any, Resp, Any],
        gateway: Gateway,
        call: AcceptedCall,
        conversation: Conversation,
        on_progress: Callable[[Progress], None] | None = None,
    ) -> None:
        self._op = op
        self._call = call
        self._waiting = _Waiting(
            gateway, call, _Stream(conversation, accepted=True), Following.RESULT, on_progress
        )
        self._completion: Completion | None = None

    @property
    def call_id(self) -> str:
        """The call a re-attach names and a cancel selects."""
        return self._call.call_id

    @property
    def deadline(self) -> float:
        """When the call ends whatever happens, in seconds since the epoch."""
        return self._call.deadline

    @property
    def attached(self) -> bool:
        """Whether the call joined one an earlier caller had already made."""
        return self._call.attached

    @property
    def is_deprecated(self) -> bool:
        """Whether the contract marks the op deprecated."""
        return self._call.deprecated

    async def completion(self, on_progress: Callable[[Progress], None] | None = None) -> Completion:
        """How the call ended, reports of its responder handed to `on_progress` once each."""
        if self._completion is None:
            followed = await self._waiting.next(on_progress)
            if isinstance(followed, _Decided | _Over):
                self._completion = followed.completion
            else:
                self._completion = _violated(
                    Violation.UNEXPECTED_FRAME, ServerFrameKind.BRANCH.value
                )
            await self._waiting.aclose()
        return self._completion

    async def result(self, on_progress: Callable[[Progress], None] | None = None) -> Resp:
        """The response of the call, or the exception it ended with."""
        return result_of(self._op, await self.completion(on_progress))

    async def cancel(self, reason: str = "") -> CallSnapshot:
        """Asks Ostrel to stop the call for every party waiting on it; a rpc of its own."""
        return await self._waiting.gateway.cancel(_cancel_request(self._call.call_id, reason))

    async def detach(self) -> None:
        """Stops waiting for the call without affecting it."""
        await self._waiting.detach()

    def tracing(self, trace: pb.TraceContext | None) -> CallHandle[Resp]:
        """The same handle, re-attaching with the context `trace` names, which is the one the call
        was submitted with, so that the spans of every re-attach join the call's."""
        self._waiting.trace = trace
        return self

    def into_branches(self) -> Branches[Resp]:
        """The call read as a Broadcast: its branches as they end."""
        self._waiting.following = Following.BRANCHES
        return Branches(self._op, self._waiting)


@dataclass(frozen=True)
class BranchResult(Generic[Resp]):
    """One branch of a Broadcast: the group that served it and how it ended."""

    op: Op[Any, Resp, Any]
    group: str
    completion: Completion

    def result(self) -> Resp:
        """The response of the branch, or the exception it ended with."""
        return result_of(self.op, self.completion)


@dataclass(frozen=True)
class Collected(Generic[Resp]):
    """How a Broadcast ended: the outcome of the call and every branch the decision lists."""

    op: Op[Any, Resp, Any]
    outcome: Completion
    branches: list[BranchResult[Resp]]

    def result(self) -> Resp:
        """The response the collect rule chose, or the exception the call ended with."""
        return result_of(self.op, self.outcome)


def _branch_completion(frame: pb.BranchResult) -> Completion:
    return completion_of_final(pb.Final(outcome=frame.outcome, payload=frame.payload))


def _branch_of(frame: pb.BranchResult) -> tuple[str, Completion]:
    if not frame.HasField("outcome"):
        raise ProtocolBroken(ProtocolViolation(Violation.BRANCH_WITHOUT_OUTCOME, frame.group))
    return frame.group, _branch_completion(frame)


def _decided(
    received: list[pb.BranchResult], listed: list[pb.BranchResult]
) -> list[pb.BranchResult]:
    """The branches a decision carries, where the frames of its stream agree with them."""
    if not listed:
        return received
    for frame in received:
        entry = next((entry for entry in listed if entry.group == frame.group), None)
        if entry is None:
            raise ProtocolBroken(ProtocolViolation(Violation.BRANCH_NOT_IN_FINAL, frame.group))
        if entry != frame:
            raise ProtocolBroken(
                ProtocolViolation(Violation.BRANCH_DIFFERS_FROM_FINAL, frame.group)
            )
    return listed


def collected_of(
    op: Op[Any, Resp, Any], outcome: Completion, listed: list[pb.BranchResult]
) -> Collected[Resp]:
    """A Broadcast that had ended when it was joined, with the branches its decision lists."""
    try:
        branches = [BranchResult(op, *_branch_of(frame)) for frame in listed]
    except ProtocolBroken as broken:
        return Collected(op, _violated(broken.violation.kind, broken.violation.subject), [])
    return Collected(op, outcome, branches)


class Branches(Generic[Resp]):
    """A Broadcast Ostrel accepted: its branches as their frames arrive, the decided call last."""

    def __init__(self, op: Op[Any, Resp, Any], waiting: _Waiting) -> None:
        self._op = op
        self._waiting = waiting
        self._received: list[pb.BranchResult] = []
        self._unyielded: list[pb.BranchResult] = []
        self._carried: tuple[int, list[str]] = (0, [])
        self._ended: Collected[Resp] | None = None

    @property
    def call_id(self) -> str:
        return self._waiting.call.call_id

    @property
    def deadline(self) -> float:
        return self._waiting.call.deadline

    async def cancel(self, reason: str = "") -> CallSnapshot:
        """Asks Ostrel to stop the call for every party waiting on it; a rpc of its own."""
        return await self._waiting.gateway.cancel(_cancel_request(self.call_id, reason))

    def __aiter__(self) -> Branches[Resp]:
        return self

    async def __anext__(self) -> BranchResult[Resp]:
        branch = await self.next_branch()
        if branch is None:
            raise StopAsyncIteration
        return branch

    def _result(self, frame: pb.BranchResult) -> BranchResult[Resp]:
        group, completion = _branch_of(frame)
        return BranchResult(self._op, group, completion)

    async def next_branch(
        self, on_progress: Callable[[Progress], None] | None = None
    ) -> BranchResult[Resp] | None:
        """The next branch to end, or None once the call is decided or cannot be followed."""
        while True:
            if self._unyielded:
                return self._result(self._unyielded.pop(0))
            if self._ended is not None:
                return None
            followed = await self._waiting.next(on_progress)
            if isinstance(followed, _Branch):
                branch = self._on_branch(followed.frame)
                if branch is not None:
                    return branch
            elif isinstance(followed, _Decided):
                self._on_decision(followed)
            else:
                self._ended = self._ended_as(followed.completion)

    def _on_branch(self, frame: pb.BranchResult) -> BranchResult[Resp] | None:
        if self._carried[0] != self._waiting.streams:
            self._carried = (self._waiting.streams, [])
        seen = next((seen for seen in self._received if seen.group == frame.group), None)
        if seen is not None:
            if frame.group in self._carried[1]:
                self._ended = self._violated(Violation.BRANCH_REPEATED, frame.group)
            elif seen != frame:
                self._ended = self._violated(Violation.BRANCH_CHANGED, frame.group)
            else:
                self._carried[1].append(frame.group)
            return None
        try:
            result = self._result(frame)
        except ProtocolBroken as broken:
            self._ended = self._violated(broken.violation.kind, broken.violation.subject)
            return None
        self._carried[1].append(frame.group)
        self._received.append(frame)
        return result

    def _on_decision(self, decision: _Decided) -> None:
        try:
            carried = _decided(self._received, decision.listed)
            branches = [self._result(frame) for frame in carried]
        except ProtocolBroken as broken:
            self._ended = self._violated(broken.violation.kind, broken.violation.subject)
            return
        self._unyielded = [
            entry
            for entry in decision.listed
            if not any(seen.group == entry.group for seen in self._received)
        ]
        self._ended = Collected(self._op, decision.completion, branches)

    def _violated(self, violation: Violation, subject: str) -> Collected[Resp]:
        return self._ended_as(_violated(violation, subject))

    def _ended_as(self, outcome: Completion) -> Collected[Resp]:
        """The call ended as `outcome` with no decision of Ostrel, with the branches received."""
        branches = [self._result(frame) for frame in self._received]
        return Collected(self._op, outcome, branches)

    async def collect(
        self, on_progress: Callable[[Progress], None] | None = None
    ) -> Collected[Resp]:
        """How the call ended, with every branch of it, from the final frame."""
        while self._ended is None:
            await self.next_branch(on_progress)
        collected = self._ended
        await self._waiting.aclose()
        return collected
