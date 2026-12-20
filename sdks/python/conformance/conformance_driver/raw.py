"""Calls built from the arguments of the vocabulary, with no stub: a payload is its text."""

from __future__ import annotations

import uuid
from typing import TYPE_CHECKING, Any, cast

from conformance_driver.shapes import refusal
from ostrel.call import CallOptions, assemble, is_op_id
from ostrel.ops import UnaryOp
from ostrel.outcome import CallFailed

if TYPE_CHECKING:
    from google.protobuf.message import Message

    from ostrel.call import Call
    from ostrel.ops import Op

Command = dict[str, Any]


class Text:
    """A message that is its own bytes, which is what a payload of the vocabulary is."""

    def __init__(self, data: bytes = b"") -> None:
        self.data = data

    @classmethod
    def FromString(cls, data: bytes) -> Text:
        return cls(data)

    def SerializeToString(self) -> bytes:
        return self.data


def raw_op(op_id: str) -> Op[Any, Any, Any]:
    """The op of a call whose request and response are text."""
    return UnaryOp(
        id=op_id,
        content_hash="",
        request_type_name="",
        request=cast("type[Message]", Text),
        response=cast("type[Message]", Text),
        errors=(),
    )


def string_of(command: Command, name: str) -> str:
    value = command.get(name)
    if not isinstance(value, str):
        raise refusal("argument", f"`{name}` is a required string")
    return value


def op_of(command: Command, name: str = "op") -> str:
    text = string_of(command, name)
    if not is_op_id(text):
        raise refusal("argument", f"{name}: `{text}` is no op name")
    return text


def whole_milliseconds(command: Command, name: str) -> int | None:
    value = command.get(name)
    if value is None:
        return None
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise refusal("argument", f"`{name}` is a number of milliseconds")
    return value


def milliseconds(command: Command, name: str) -> float | None:
    whole = whole_milliseconds(command, name)
    return None if whole is None else whole / 1000


def options_of(command: Command) -> CallOptions:
    """The options of a call the arguments of a command name."""
    options: CallOptions = {}
    timeout = milliseconds(command, "timeout_ms")
    if timeout is not None:
        options["timeout"] = timeout
    if isinstance(command.get("user_token"), str):
        options["on_behalf_of"] = command["user_token"]
    if isinstance(command.get("target_group"), str):
        options["target_group"] = command["target_group"]
    if isinstance(command.get("metadata"), dict):
        options["metadata"] = {
            name: value if isinstance(value, str) else ""
            for name, value in command["metadata"].items()
        }
    return options


def call_of(command: Command, wall: float) -> tuple[Op[Any, Any, Any], Call]:
    """The call a command describes, as a program that holds no stub assembles it."""
    op_id = op_of(command)
    options = options_of(command)
    key = command["key"] if isinstance(command.get("key"), str) else ""
    keying = _keying(command.get("dedup"), key)
    payload = b"" if command.get("opening") is True else string_of_or(command, "payload").encode()
    try:
        call = assemble(
            payload,
            contract=(op_id, string_of_or(command, "request_type"), ""),
            options=options,
            wall=wall,
            keying=keying,
        )
    except CallFailed as failed:
        raise refusal("argument", failed.detail) from failed
    return raw_op(op_id), call


def text_of_payload(message: Any) -> str:  # noqa: ANN401
    """The text a raw message carries."""
    return str(message.data.decode("utf-8", errors="replace"))


def string_of_or(command: Command, name: str) -> str:
    value = command.get(name)
    return value if isinstance(value, str) else ""


def _keying(dedup: object, key: str) -> tuple[str, bool]:
    if dedup is None:
        return key, False
    if dedup == "header":
        return key, bool(key)
    if dedup == "generated":
        return key or str(uuid.uuid4()), True
    if dedup == "request":
        return "", True
    raise refusal("argument", f"dedup `{dedup}` is no mode")
