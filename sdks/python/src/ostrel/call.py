"""A call as the gateway is asked for it, and what no call can say, refused before it is sent."""

from __future__ import annotations

import os
import re
import uuid
from dataclasses import dataclass, field, replace
from typing import TYPE_CHECKING, Any, NoReturn, TypedDict

from google.protobuf.duration_pb2 import Duration

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import CallFailed, Interruption

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping

    from google.protobuf.message import Message

    from ostrel.ops import Op

MAX_TIMEOUT = 315_576_000_000.0
MAX_GROUP_BYTES = 63
MAX_REASON_CHARACTERS = 256
_NANOS = 1_000_000_000
_RESERVED_NAMES = frozenset({"authorization", "traceparent", "tracestate", "baggage"})
_RESERVED_PREFIXES = ("ostrel-", "grpc-")
_NAME_CHARACTERS = frozenset("abcdefghijklmnopqrstuvwxyz0123456789-_.")
_GROUP_FIRST = frozenset("abcdefghijklmnopqrstuvwxyz0123456789")
_UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


class CallOptions(TypedDict, total=False):
    """What a caller tightens on a call."""

    on_behalf_of: str
    timeout: float
    metadata: Mapping[str, str]
    target_group: str
    idempotency_key: str
    on_progress: Callable[[Any], None]


class IdError(ValueError):
    """Text that is no prefixed id."""


class CallIdError(IdError):
    """Text that is no call id."""


class CancelReasonError(ValueError):
    """A cancel reason the gateway would not take."""


def prefixed_id(text: str, prefix: str, error: type[IdError] = IdError) -> str:
    """`text` if it is `prefix` and a lowercase, hyphenated UUID of version 7."""
    if not text:
        message = "identifier is empty"
    elif any(character.isspace() for character in text):
        message = "identifier contains whitespace"
    elif not text.startswith(prefix):
        message = f"identifier must start with `{prefix}`"
    elif not _UUID.fullmatch(text[len(prefix) :]):
        message = "identifier must continue with a lowercase, hyphenated UUID"
    elif (version := text[len(prefix) + 14]) != "7":
        message = f"identifier must hold a version 7 UUID, found version {int(version, 16)}"
    elif text[len(prefix) + 19] not in "89ab":
        message = "identifier must hold an RFC 9562 variant UUID"
    else:
        return text
    raise error(message)


def call_id(text: str) -> str:
    """`text` if it is a call id: `c_` and a lowercase, hyphenated UUID of version 7."""
    return prefixed_id(text, "c_", CallIdError)


_IDENTIFIER = re.compile(r"[A-Za-z_][A-Za-z0-9_]*", re.ASCII)
_DIGITS = frozenset("0123456789")


def _is_positive_number(text: str) -> bool:
    return bool(text) and text[0] != "0" and all(character in _DIGITS for character in text)


def _is_major_version(segment: str) -> bool:
    if not segment.startswith("v"):
        return False
    numbered = segment[1:]
    end = 0
    while end < len(numbered) and numbered[end] in _DIGITS:
        end += 1
    major, pre_release = numbered[:end], numbered[end:]
    if not _is_positive_number(major):
        return False
    if not pre_release:
        return True
    for prefix in ("alpha", "beta"):
        if pre_release.startswith(prefix):
            return _is_positive_number(pre_release[len(prefix) :])
    return False


def is_op_id(text: str) -> bool:
    """Whether `text` is an op id: `package.Service/Method`, its package ends in a major version."""
    qualified, slash, method = text.partition("/")
    package, dot, service = qualified.rpartition(".")
    if not (slash and method and dot and package and service):
        return False
    if not (_IDENTIFIER.fullmatch(service) and _IDENTIFIER.fullmatch(method)):
        return False
    segments = package.split(".")
    return all(_IDENTIFIER.fullmatch(segment) for segment in segments) and _is_major_version(
        segments[-1]
    )


def cancel_reason(text: str) -> str:
    """`text` if it is short enough to be the reason of a cancel."""
    if len(text) > MAX_REASON_CHARACTERS:
        message = f"a cancel reason has {len(text)} characters, more than {MAX_REASON_CHARACTERS}"
        raise CancelReasonError(message)
    return text


def duration_of(seconds: float) -> Duration:
    """`seconds` as a protobuf duration, to the nanosecond."""
    whole, nanos = divmod(round(seconds * _NANOS), _NANOS)
    return Duration(seconds=whole, nanos=nanos)


def request_id(wall: float) -> str:
    """A version 7 UUID that starts at `wall`, the id of one logical call in logs."""
    milliseconds = int(wall * 1000).to_bytes(6, "big")
    random = bytearray(os.urandom(10))
    random[0] = (random[0] & 0x0F) | 0x70
    random[2] = (random[2] & 0x3F) | 0x80
    return str(uuid.UUID(bytes=milliseconds + bytes(random)))


@dataclass(frozen=True)
class Call:
    """One call, ready to be submitted, as often as the SDK may submit it."""

    op: str
    request: bytes | None
    request_type: str
    descriptor_hash: str
    client_request_id: str
    on_behalf_of: str = field(default="", repr=False)
    timeout: float | None = None
    target_group: str = ""
    metadata: tuple[tuple[str, str], ...] = ()
    idempotency_key: str = ""
    is_keyed: bool = False
    trace: pb.TraceContext | None = field(default=None, repr=False, compare=False)

    def with_timeout(self, seconds: float) -> Call:
        """This call, given `seconds` and no more."""
        return replace(self, timeout=seconds)

    def header(self) -> pb.CallHeader:
        header = pb.CallHeader(
            op=self.op,
            payload=self.request,
            on_behalf_of=self.on_behalf_of,
            idempotency_key=self.idempotency_key,
            target_group=self.target_group,
            metadata=dict(self.metadata),
            descriptor_hash=self.descriptor_hash,
            client_request_id=self.client_request_id,
            type_name=self.request_type,
        )
        if self.timeout is not None:
            header.timeout.CopyFrom(duration_of(self.timeout))
        if self.trace is not None:
            header.trace.CopyFrom(self.trace)
        return header


def _refuse(detail: str) -> NoReturn:
    raise CallFailed.interrupted(Interruption.invalid_request(detail))


def _user_token(text: str) -> str:
    if not text:
        reason = "a user token is empty"
    elif any(character.isspace() for character in text):
        reason = "a user token contains whitespace"
    else:
        return text
    _refuse(f"the user token of the call is not valid: {reason}")


def timeout_of(seconds: float) -> float:
    if not seconds > 0:
        reason = "a call timeout must be longer than no time at all"
    elif seconds > MAX_TIMEOUT:
        reason = "a call timeout must be short enough to travel as a protobuf duration"
    else:
        return seconds
    _refuse(f"the timeout of the call is not valid: {reason}")


def _group(text: str) -> str:
    reason = group_fault(text)
    if reason is not None:
        _refuse(f"the target group of the call is not valid: {reason}")
    return text


def group_fault(text: str) -> str | None:
    if not text:
        return "group name is empty"
    length = len(text.encode())
    if length > MAX_GROUP_BYTES:
        return f"group name is {length} bytes long, longer than {MAX_GROUP_BYTES}"
    if text[0] not in _GROUP_FIRST:
        return f"group name must start with a lowercase ASCII letter or digit, found {text[0]!r}"
    position = 0
    for character in text:
        if character not in _NAME_CHARACTERS:
            return (
                "group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, "
                f"found {character!r} at byte {position}"
            )
        position += len(character.encode())
    return None


def _metadata_name(name: str) -> str:
    if not name:
        reason = "a metadata name is empty"
    elif any(character.isupper() for character in name):
        reason = "a metadata name must be lowercase"
    elif (illegal := next((c for c in name if c not in _NAME_CHARACTERS), None)) is not None:
        reason = f"a metadata name must not contain `{illegal}`"
    elif name in _RESERVED_NAMES or name.startswith(_RESERVED_PREFIXES):
        reason = "the name is one Ostrel keeps for itself and never forwards"
    else:
        return name
    _refuse(f"the metadata name of the call is not valid: {reason}")


def prepare(
    op: Op[Any, Any, Any], request: Message | None, options: CallOptions, wall: float
) -> Call:
    """The call of `op` with `request` and `options`, or the failure of a call no one can make.

    No `request` is the opening of a stream-request or a channel, whose header carries no payload.

    Every refusal is `REJECTED` with `INVALID_ARGUMENT` and executed `NO`, made before anything
    reaches the wire.
    """
    if request is not None and op.key_field is not None and op.key_field.is_empty(request):
        _refuse(f"the idempotency key field `{op.key_field.path}` of `{op.id}` is empty")
    key = options.get("idempotency_key")
    if key is not None and op.keying not in ("header", "generated"):
        _refuse(f"the op `{op.id}` takes no idempotency key in the header of a call")
    if "target_group" in options and not op.targets_group:
        _refuse(f"the op `{op.id}` takes no target group")
    if key == "":
        _refuse(f"the idempotency key of `{op.id}` is empty")
    keyed = False
    if op.at_least_once:
        if op.keying == "generated":
            key = key or str(uuid.uuid4())
            keyed = True
        elif op.key_field is not None:
            keyed = True
    return assemble(
        None if request is None else request.SerializeToString(),
        contract=(op.id, op.request_type_name, op.content_hash),
        options=options,
        wall=wall,
        keying=(key or "", keyed),
    )


def assemble(
    request: bytes | None,
    *,
    contract: tuple[str, str, str],
    options: CallOptions,
    wall: float,
    keying: tuple[str, bool],
) -> Call:
    """The call with the bytes of its request, which a stub makes from the contract and a program
    that holds no stub makes itself: `contract` is the op, the request type name and the
    descriptor hash, `keying` the idempotency key the header carries and whether the call may be
    submitted again. Every option is checked here."""
    op_id, request_type, descriptor_hash = contract
    on_behalf_of = _user_token(options["on_behalf_of"]) if "on_behalf_of" in options else ""
    timeout = timeout_of(options["timeout"]) if "timeout" in options else None
    group = _group(options["target_group"]) if "target_group" in options else ""
    metadata = tuple(
        (_metadata_name(name), value) for name, value in options.get("metadata", {}).items()
    )
    return Call(
        op=op_id,
        request=request,
        request_type=request_type,
        descriptor_hash=descriptor_hash,
        client_request_id=request_id(wall),
        on_behalf_of=on_behalf_of,
        timeout=timeout,
        target_group=group,
        metadata=metadata,
        idempotency_key=keying[0],
        is_keyed=keying[1],
    )
