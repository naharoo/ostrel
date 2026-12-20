"""The commands on streaming calls: open, send, close, drop, read, respond and cancel."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any, ClassVar, cast

from conformance_driver.raw import (
    Command,
    Text,
    op_of,
    options_of,
    string_of,
    string_of_or,
    text_of_payload,
)
from conformance_driver.shapes import (
    DriverError,
    Shape,
    completion_shape,
    failure_shape,
    refusal,
    snapshot_shape,
)
from ostrel.call import CallIdError, CancelReasonError
from ostrel.gateway_rpcs import RpcFailed
from ostrel.ops import ChannelOp, Declared, Op, RequestStreamOp, StreamRequestOp
from ostrel.outcome import CallFailed
from ostrel.streaming import SendError

if TYPE_CHECKING:
    from google.protobuf.message import Message

    from ostrel.client import Ostrel

_OPS: dict[str, type[Op[Any, Any, Any]]] = {
    "request_stream": RequestStreamOp,
    "stream_request": StreamRequestOp,
    "channel": ChannelOp,
}


class _AnyName(str):
    """A type name equal to every name, which keeps the last one it was compared with: the
    errors of a raw op are whatever the responder reports."""

    last = ""

    def __eq__(self, other: object) -> bool:
        if isinstance(other, str):
            _AnyName.last = other
        return True

    def __hash__(self) -> int:
        return 0


class AnyError(Declared[Any]):
    """The error of a raw op, with the name it was reported under."""

    type_name: ClassVar[str] = _AnyName()
    message_type: ClassVar[type[Message]] = cast("type[Message]", Text)

    def __init__(self, payload: Any, **arguments: Any) -> None:  # noqa: ANN401
        super().__init__(payload, **arguments)
        self.reported_type = _AnyName.last


class Streams:
    """The streams a scenario names, and the commands that use them."""

    def __init__(self) -> None:
        self._streams: dict[str, Any] = {}

    async def run(self, ostrel: Ostrel, name: str, command: Command) -> Shape:
        try:
            return await self._dispatch(ostrel, name, command)
        except (CallIdError, CancelReasonError) as error:
            raise refusal("argument", error) from error
        except RpcFailed as error:
            raise refusal("rpc", error) from error

    async def _dispatch(self, ostrel: Ostrel, name: str, command: Command) -> Shape:
        if name == "open_stream":
            return await self._open(ostrel, command)
        handlers = {
            "send_item": self._send,
            "close_sender": self._close,
            "drop_sender": self._drop,
            "next_item": self._next,
            "stream_response": self._response,
            "cancel_stream": self._cancel,
        }
        return await handlers[name](command)

    def _stream(self, command: Command) -> Any:  # noqa: ANN401
        stream = self._streams.get(string_of(command, "stream"))
        if stream is None:
            raise refusal("argument", "no such stream")
        return stream

    async def _open(self, ostrel: Ostrel, command: Command) -> Shape:
        pattern = string_of(command, "pattern")
        kind = _OPS.get(pattern)
        if kind is None:
            raise refusal("argument", f"pattern `{pattern}` is no pattern")
        op = kind(
            id=op_of(command),
            content_hash="",
            request_type_name=string_of_or(command, "request_type"),
            request=cast("type[Message]", Text),
            response=cast("type[Message]", Text),
            errors=(AnyError,),
        )
        options = options_of(command)
        opening = command.get("first_item")
        first = Text(opening.encode()) if isinstance(opening, str) else None
        try:
            if pattern == "request_stream":
                stream: Any = ostrel.request_stream(
                    cast("RequestStreamOp[Any, Any, Any]", op),
                    cast("Message", Text(string_of_or(command, "payload").encode())),
                    **options,
                )
            elif pattern == "stream_request":
                stream = ostrel.stream_request(
                    cast("StreamRequestOp[Any, Any, Any]", op), first=first, **options
                )
            else:
                stream = ostrel.channel(
                    cast("ChannelOp[Any, Any, Any]", op), first=first, **options
                )
            call_id = await stream.open()
        except CallFailed as failed:
            raise DriverError(failure_shape(failed)) from failed
        self._streams[string_of(command, "stream")] = stream
        return {"opened": {"call_id": call_id}}

    async def _send(self, command: Command) -> Shape:
        stream = self._stream(command)
        try:
            await stream.send(Text(string_of(command, "item").encode()))
        except SendError as error:
            raise refusal("send", error) from error
        except CallFailed as failed:
            raise refusal("send", failed.detail) from failed
        return {"sent": True}

    async def _close(self, command: Command) -> Shape:
        await self._stream(command).close()
        return {"closed": True}

    async def _drop(self, command: Command) -> Shape:
        self._stream(command).abort()
        return {"dropped": True}

    async def _next(self, command: Command) -> Shape:
        stream = self._stream(command)
        try:
            item = await stream.__anext__()
        except StopAsyncIteration:
            return {"ended": None}
        except AnyError as error:
            return {
                "ended": {
                    "declared": {
                        "type": error.reported_type,
                        "payload": text_of_payload(error.payload),
                        "retryable": error.retryable,
                        "message": error.message,
                        "executed": error.executed.name,
                    }
                }
            }
        except CallFailed as failed:
            return {"ended": {"failed": failure_shape(failed)}}
        return {"item": text_of_payload(item)}

    async def _response(self, command: Command) -> Shape:
        completion = await self._stream(command).completion()
        return {"completion": completion_shape(completion)}

    async def _cancel(self, command: Command) -> Shape:
        reason = command.get("reason")
        snapshot = await self._stream(command).cancel(reason if isinstance(reason, str) else "")
        return {"snapshot": snapshot_shape(snapshot)}
