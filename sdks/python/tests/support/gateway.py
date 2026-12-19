"""A scripted gateway node: the frames it answers a call with are moves the test makes."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.token import AssertionEmptyError, TokenError
from support.manual_time import WALL_START

if TYPE_CHECKING:
    from support.peer import PeerConnection, PeerStream

CALL = "c_0192e0a0-7b3c-7000-8000-000000000001"
OTHER_CALL = "c_0192e0a0-7b3c-7000-8000-000000000002"
WALL = WALL_START
DEADLINE = WALL + 60.0


def accepted(
    call: str = CALL,
    *,
    deadline: float | None = DEADLINE,
    attached: bool = False,
    deprecated: bool = False,
    keepalive: float | None = None,
) -> pb.InvokeServerFrame:
    frame = pb.InvokeServerFrame()
    body = frame.accepted
    body.call_id = call
    body.attached = attached
    body.deprecated = deprecated
    if deadline is not None:
        body.deadline.seconds = int(deadline)
        body.deadline.nanos = round((deadline % 1) * 1e9)
    if keepalive is not None:
        body.keepalive_interval.seconds = int(keepalive)
        body.keepalive_interval.nanos = round((keepalive % 1) * 1e9)
    return frame


def empty_assertion() -> TokenError:
    return AssertionEmptyError(Path("/a"))


def final(  # noqa: PLR0913
    code: int = pb.OK,
    payload: bytes = b"",
    *,
    executed: int = pb.YES,
    detail: str = "",
    app_error: pb.AppError | None = None,
    branches: list[pb.BranchResult] | None = None,
) -> pb.InvokeServerFrame:
    frame = pb.InvokeServerFrame()
    body = frame.final
    body.outcome.code = code  # type: ignore[assignment]
    body.outcome.executed = executed  # type: ignore[assignment]
    body.outcome.detail = detail
    body.payload = payload
    if app_error is not None:
        body.outcome.app_error.CopyFrom(app_error)
    body.branches.extend(branches or [])
    return frame


def progress(percent: int | None, message: str = "") -> pb.InvokeServerFrame:
    frame = pb.InvokeServerFrame()
    if percent is not None:
        frame.progress.percent = percent
    frame.progress.message = message
    return frame


def keepalive() -> pb.InvokeServerFrame:
    return pb.InvokeServerFrame(keepalive=pb.Keepalive())


def moved(reason: str = "draining") -> pb.InvokeServerFrame:
    return pb.InvokeServerFrame(moved=pb.Moved(reason=reason))


def item() -> pb.InvokeServerFrame:
    return pb.InvokeServerFrame(item=pb.Item(seq=1))


def credit_frame() -> pb.InvokeServerFrame:
    return pb.InvokeServerFrame(credits=pb.Credits(items=1))


def branch(group: str, code: int = pb.OK, payload: bytes = b"") -> pb.BranchResult:
    result = pb.BranchResult(group=group, payload=payload)
    result.outcome.code = code  # type: ignore[assignment]
    result.outcome.executed = pb.YES
    return result


def branch_frame(group: str, code: int = pb.OK, payload: bytes = b"") -> pb.InvokeServerFrame:
    return pb.InvokeServerFrame(branch=branch(group, code, payload))


@dataclass
class Invocation:
    """One Invoke or Attach the client opened: what it said first, and the means to answer it."""

    stream: PeerStream
    header: pb.CallHeader
    attached: pb.AttachHeader

    @property
    def metadata(self) -> dict[str, str]:
        return self.stream.headers

    def send(self, frame: pb.InvokeServerFrame) -> None:
        self.stream.send(frame.SerializeToString())

    def respond(self) -> None:
        self.stream.respond()

    def end(self, status: int = 0, message: str = "") -> None:
        self.stream.finish(status, message)

    def accept(self, call: str = CALL, **fields: Any) -> None:  # noqa: ANN401
        """Answers the rpc and says the call is accepted."""
        self.respond()
        self.send(accepted(call, **fields))


class GatewayNode:
    """The scripted peer of one connection, reading what a client opens as a gateway would."""

    def __init__(self, node: PeerConnection) -> None:
        self.node = node

    async def invoke(self) -> Invocation:
        stream = await self.node.request()
        frame = pb.InvokeClientFrame.FromString(await stream.message())
        assert frame.WhichOneof("frame") == "header"
        return Invocation(stream, frame.header, pb.AttachHeader())

    async def attach(self) -> Invocation:
        stream = await self.node.request()
        frame = pb.AttachClientFrame.FromString(await stream.message())
        assert frame.WhichOneof("frame") == "header"
        return Invocation(stream, pb.CallHeader(), frame.header)
