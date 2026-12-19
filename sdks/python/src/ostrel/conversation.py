"""The stream of one call as a caller reads it: its frames, the silence of its gateway, its end."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel import waits
from ostrel.call import CallIdError, call_id
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import (
    Completion,
    ProtocolBroken,
    ProtocolViolation,
    RpcCode,
    ServerFrameKind,
    StreamBreak,
    Violation,
    completion_of_final,
)
from ostrel.rpc import RpcError, read_frame
from ostrel.snapshot import time_of
from ostrel.timing import Elapsed
from ostrel.transport import TransportError

if TYPE_CHECKING:
    from ostrel.timing import Time
    from ostrel.transport import CallStream, Connection

KEEPALIVE_INTERVAL = 30.0
SHORTEST_KEEPALIVE_INTERVAL = 1.0
LONGEST_KEEPALIVE_INTERVAL = 3600.0
MISSED_KEEPALIVES = 3
DETACH_GRACE = 5.0
MAX_PERCENT = 100

_UNEXPECTED = {
    "item": ServerFrameKind.ITEM,
    "credits": ServerFrameKind.CREDITS,
    "progress": ServerFrameKind.PROGRESS,
    "branch": ServerFrameKind.BRANCH,
}


class StreamBroke(Exception):  # noqa: N818
    """The stream of a call broke, which the caller may recover from by attaching again."""

    def __init__(self, broken: StreamBreak) -> None:
        super().__init__(broken.message)
        self.broken = broken


@dataclass(frozen=True)
class AcceptedCall:
    """A call the gateway accepted, as it said so."""

    call_id: str
    deadline: float
    attached: bool
    deprecated: bool
    keepalive_interval: float
    up_credits: int
    up_credit_bytes: int


@dataclass(frozen=True)
class Accepted:
    call: AcceptedCall


@dataclass(frozen=True)
class Progress:
    """What a responder reported of a call's progress."""

    percent: int | None
    message: str
    at: float | None


@dataclass(frozen=True)
class Branch:
    frame: pb.BranchResult


@dataclass(frozen=True)
class Completed:
    completion: Completion


@dataclass(frozen=True)
class Decided:
    completion: Completion
    branches: list[pb.BranchResult]


Read = Accepted | Progress | Branch | Completed | Decided


@dataclass(frozen=True)
class StreamItem:
    """One item the responder sent on a streaming call."""

    payload: bytes


@dataclass(frozen=True)
class StreamCredits:
    """What the node added to the grant the caller sends items against."""

    items: int
    bytes: int


@dataclass(frozen=True)
class StreamFinal:
    """How a streaming call ended: the last frame of its stream."""

    completion: Completion


StreamRead = Accepted | StreamItem | StreamCredits | StreamFinal


def _keepalive_of(accepted: pb.Accepted) -> float:
    if not accepted.HasField("keepalive_interval"):
        return KEEPALIVE_INTERVAL
    named = accepted.keepalive_interval.seconds + accepted.keepalive_interval.nanos / 1e9
    if named <= 0:
        return KEEPALIVE_INTERVAL
    return min(max(named, SHORTEST_KEEPALIVE_INTERVAL), LONGEST_KEEPALIVE_INTERVAL)


def accepted_call(frame: pb.Accepted) -> AcceptedCall:
    """The call `frame` accepts, or `ProtocolBroken` where it cannot be read."""
    try:
        identified = call_id(frame.call_id)
    except CallIdError as error:
        violation = ProtocolViolation(Violation.ACCEPTED_NOT_A_CALL_ID, frame.call_id)
        raise ProtocolBroken(violation) from error
    if not frame.HasField("deadline"):
        raise ProtocolBroken(ProtocolViolation(Violation.ACCEPTED_WITHOUT_DEADLINE))
    deadline = time_of(frame.deadline)
    if deadline is None:
        raise ProtocolBroken(ProtocolViolation(Violation.ACCEPTED_DEADLINE_NOT_A_TIME))
    return AcceptedCall(
        call_id=identified,
        deadline=deadline,
        attached=frame.attached,
        deprecated=frame.deprecated,
        keepalive_interval=_keepalive_of(frame),
        up_credits=frame.up_credits,
        up_credit_bytes=frame.up_credit_bytes,
    )


def _broken_by(error: RpcError) -> StreamBreak:
    if error.from_transport:
        return StreamBreak.closed()
    return StreamBreak.rpc(error.code, error.message)


class Conversation:
    """The frames of one call stream, and the means to leave it."""

    def __init__(
        self,
        stream: CallStream,
        time: Time,
        *,
        generation: int | None,
        owned: Connection | None,
        detach_frame: bytes,
    ) -> None:
        self._stream = stream
        self._time = time
        self._owned = owned
        self._detach_frame = detach_frame
        self.generation = generation
        """The shared connection the stream is on, which a silent gateway has abandoned."""
        self.keepalive_interval = KEEPALIVE_INTERVAL

    @classmethod
    def of_invoke(
        cls,
        stream: CallStream,
        time: Time,
        *,
        generation: int | None,
        owned: Connection | None = None,
    ) -> Conversation:
        frame = pb.InvokeClientFrame(detach=pb.Detach())
        return cls(
            stream, time, generation=generation, owned=owned, detach_frame=frame.SerializeToString()
        )

    @classmethod
    def of_attach(
        cls,
        stream: CallStream,
        time: Time,
        *,
        generation: int | None,
        owned: Connection | None = None,
    ) -> Conversation:
        frame = pb.AttachClientFrame(detach=pb.Detach())
        return cls(
            stream, time, generation=generation, owned=owned, detach_frame=frame.SerializeToString()
        )

    async def _next_frame(self) -> tuple[str, pb.InvokeServerFrame]:
        while True:
            silence = self.keepalive_interval * MISSED_KEEPALIVES
            try:
                frame = await self._time.timeout(
                    waits.KEEPALIVE_SILENCE, silence, read_frame(self._stream, pb.InvokeServerFrame)
                )
            except Elapsed:
                raise StreamBroke(StreamBreak.silent(int(silence))) from None
            except RpcError as error:
                raise StreamBroke(_broken_by(error)) from error
            if frame is None:
                raise StreamBroke(self._ended())
            kind = frame.WhichOneof("frame")
            if kind is None:
                raise ProtocolBroken(ProtocolViolation(Violation.EMPTY_FRAME))
            if kind != "keepalive":
                return kind, frame

    def _ended(self) -> StreamBreak:
        status = self._stream.status
        if status is None or status.code == RpcCode.OK.value:
            return StreamBreak.closed()
        return StreamBreak.rpc(RpcCode.from_wire(status.code), status.message)

    async def read(self) -> Read:
        """The next frame of a call that answers one response, with keepalives left out.

        Raises `StreamBroke` where the stream broke, silent or ended, and `ProtocolBroken` where
        the gateway sent what a call of this kind is never sent.
        """
        kind, frame = await self._next_frame()
        if kind == "accepted":
            call = accepted_call(frame.accepted)
            self.keepalive_interval = call.keepalive_interval
            return Accepted(call)
        if kind == "progress":
            return _progress_of(frame.progress)
        if kind == "final":
            completion = completion_of_final(frame.final)
            branches = list(frame.final.branches)
            return Decided(completion, branches) if branches else Completed(completion)
        if kind == "moved":
            raise StreamBroke(StreamBreak.moved(frame.moved.reason))
        if kind == "branch":
            return Branch(frame.branch)
        raise ProtocolBroken(ProtocolViolation(Violation.UNEXPECTED_FRAME, _UNEXPECTED[kind].value))

    async def read_streaming(self) -> StreamRead:
        """The next frame of a streaming call, with keepalives left out.

        Raises `StreamBroke` where the stream broke, silent, moved or ended, and `ProtocolBroken`
        where the gateway sent what a streaming call is never sent.
        """
        kind, frame = await self._next_frame()
        if kind == "accepted":
            call = accepted_call(frame.accepted)
            self.keepalive_interval = call.keepalive_interval
            return Accepted(call)
        if kind == "item":
            return StreamItem(frame.item.payload)
        if kind == "credits":
            return StreamCredits(frame.credits.items, frame.credits.bytes)
        if kind == "final":
            return StreamFinal(completion_of_final(frame.final))
        if kind == "moved":
            raise StreamBroke(StreamBreak.moved(frame.moved.reason))
        raise ProtocolBroken(ProtocolViolation(Violation.UNEXPECTED_FRAME, _UNEXPECTED[kind].value))

    async def write(self, frame: pb.InvokeClientFrame) -> None:
        """Writes one frame of the caller to the stream, waiting for the gateway's window.

        Raises `TransportError` where the stream cannot take it.
        """
        await self._stream.write(frame.SerializeToString())

    async def detach(self) -> None:
        """Tells the gateway the caller is leaving, and waits up to five seconds for it to close."""
        try:
            await self._stream.write(self._detach_frame)
        except TransportError:
            return
        try:
            await self._time.timeout(waits.DETACH_GRACE, DETACH_GRACE, self._until_closed())
        except Elapsed:
            self._stream.cancel()

    async def _until_closed(self) -> None:
        try:
            data = await self._stream.read()
            while data is not None:
                data = await self._stream.read()
        except TransportError:
            return

    async def aclose(self) -> None:
        """Ends the stream, and the connection it owns."""
        self._stream.cancel()
        if self._owned is not None:
            await self._owned.aclose()


def _progress_of(frame: pb.Progress) -> Progress:
    percent = frame.percent if frame.HasField("percent") else None
    if percent is not None and percent > MAX_PERCENT:
        raise ProtocolBroken(ProtocolViolation(Violation.PROGRESS_OUT_OF_RANGE, str(percent)))
    at = time_of(frame.at) if frame.HasField("at") else None
    return Progress(percent, frame.message, at)
