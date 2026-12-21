"""Every name the Rust SDK exports from its root has a counterpart in `ostrel.__all__`, or a reason
why Python has none."""

from __future__ import annotations

import re
import typing
from pathlib import Path

import pytest

import ostrel
from ostrel import config, gateway_rpcs, outcome, token

LIB = Path(__file__).resolve().parents[3] / "crates/ostrel-sdk/src/lib.rs"

COUNTERPARTS = {
    "Call": "CallOptions",
    "CancelReasonError": "CancelReasonError",
    "Attachment": "Attachment",
    "CAPABILITIES": "CAPABILITIES",
    "Client": "Ostrel",
    "RESPONDER_CAPABILITIES": "RESPONDER_CAPABILITIES",
    "SDK_NAME": "SDK_NAME",
    "SDK_VERSION": "SDK_VERSION",
    "AuthMethod": "AuthMethod",
    "ClientId": "ClientId",
    "ClientIdError": "ClientIdError",
    "ClientSecret": "ClientSecret",
    "ClientSecretError": "EmptyClientSecretError",
    "Config": "Config",
    "ConfigError": "ConfigError",
    "Credentials": "Credentials",
    "Endpoint": "Endpoint",
    "EndpointError": "EndpointError",
    "PrivateKey": "PrivateKey",
    "PrivateKeyError": "PrivateKeyError",
    "Settings": "Settings",
    "UnknownAuthMethod": "UnknownAuthMethodError",
    "AcceptedCall": "AcceptedCall",
    "ProgressReport": "Progress",
    "RpcFailed": "RpcFailed",
    "BranchResult": "BranchResult",
    "BroadcastHandle": "Branches",
    "CallHandle": "CallHandle",
    "Collected": "Collected",
    "CallError": "CallFailed",
    "Completion": "Completion",
    "Declared": "Declared",
    "DeclaredError": "DeclaredError",
    "Executed": "Executed",
    "Failure": "CallFailed",
    "Interruption": "Interruption",
    "OutcomeCode": "OutcomeCode",
    "ProtocolViolation": "Violation",
    "RejectReason": "RejectReason",
    "ServerFrameKind": "ServerFrameKind",
    "StreamBroken": "StreamBreak",
    "AttributeValue": "AttributeValue",
    "Attributes": "Attributes",
    "Cancelled": "Cancelled",
    "Ctx": "Ctx",
    "ForwardedToken": "ForwardedToken",
    "Identity": "Identity",
    "SessionViolation": "SessionViolation",
    "DeclaredReply": "DeclaredReply",
    "Handled": "Handled",
    "Handler": "Handler",
    "Handlers": "Handlers",
    "HandlersError": "HandlersError",
    "InstanceLabels": "InstanceLabels",
    "InstanceLabelsError": "InstanceLabelsError",
    "RegistrationError": "RegistrationError",
    "Ready": "Ready",
    "Serve": "Serve",
    "ServeError": "ServeError",
    "Incoming": "Incoming",
    "IncomingError": "IncomingError",
    "RawIncoming": "RawIncoming",
    "RawSender": "RawSender",
    "Sender": "Sender",
    "StreamKind": "StreamKind",
    "RpcCode": "RpcCode",
    "require_runtime": "require_runtime",
    "CallSnapshot": "CallSnapshot",
    "CallState": "CallState",
    "ItemSender": "ClientStream",
    "ItemStream": "ServerStream",
    "SendError": "SendError",
    "Moment": "Moment",
    "Time": "Time",
    "TimeSource": "TimeSource",
    "Wait": "Wait",
    "TokenError": "TokenError",
    "ConnectError": "AuthorityError",
    "IdError": "IdError",
}

ABSENT = {
    "CallTimeout": "a timeout is a float of seconds the call checks",
    "CallTimeoutError": "a timeout that is not valid raises ValueError when the call is made",
    "CancelReason": "a cancel reason is a str, checked when it is sent",
    "ClientRequestId": "the request id is made by the client and never named by a caller",
    "MetadataName": "metadata is a mapping of str to str, checked when the call is made",
    "MetadataNameError": "metadata is a mapping of str to str, checked when the call is made",
    "UserToken": "on_behalf_of is a str, checked when the call is made",
    "UserTokenError": "on_behalf_of is a str, checked when the call is made",
    "BroadcastAttachment": "attach_branches returns Branches or Collected",
    "ClientError": "connect raises ConfigError, TokenError or AuthorityError itself",
    "StatusRead": "call_status returns the CallSnapshot",
    "BranchStream": "Branches is the one handle of a Broadcast",
    "CancelError": "cancel raises CancelReasonError or RpcFailed",
    "ProgressObserver": "on_progress is a callable",
    "HandlerError": "a handler raises HandlerCancelled or UndeclaredError",
    "HandlerFuture": "a handler is a coroutine function",
    "IntoHandlers": "Serve takes Handlers",
    "ResponseWait": "ClientStream.response is the awaitable",
    "StreamEnded": "an ended stream ends the iteration or raises CallFailed",
    "Sleep": "Time.sleep is a coroutine",
    "Stream": "a ServerStream is an async iterator",
    "ContentHash": "a content hash is a str",
    "op_id": "a stub writes the op id as a str",
    "content_hash": "a stub writes the content hash as a str",
    "AttemptNumber": "an attempt number is an int",
    "AttemptNumberError": "an attempt number is an int",
    "AttemptRef": "an attempt reference is a pair of ints and str",
    "Branch": "a branch is named by its group, a str",
    "CallId": "a call id is a str, checked by CallIdError",
    "ContractPackage": "a contract package is a str",
    "ContractPackageError": "a contract package is a str",
    "GroupName": "a group is a str, checked when it is used",
    "GroupNameError": "a group is a str, checked when it is used",
    "OpId": "an op id is a str, checked by is_op_id",
    "OpIdError": "an op id is a str, checked by is_op_id",
    "RegId": "a registration id is a str",
}


def rust_names() -> set[str]:
    names: set[str] = set()
    for statement in re.findall(r"pub use ([^;]+);", LIB.read_text(encoding="utf-8")):
        listed = re.search(r"\{([^}]*)\}", statement)
        parts = listed.group(1).split(",") if listed else [statement.rsplit("::", 1)[-1]]
        names.update(part.strip() for part in parts if part.strip())
    return names


def test_the_names_read_from_the_rust_root_are_the_ones_this_table_accounts_for() -> None:
    assert rust_names() == set(COUNTERPARTS) | set(ABSENT)


def test_a_rust_name_has_a_counterpart_or_a_reason_and_never_both() -> None:
    assert set(COUNTERPARTS) & set(ABSENT) == set()


@pytest.mark.parametrize(("rust", "python"), sorted(COUNTERPARTS.items()))
def test_the_counterpart_of_a_rust_name_is_exported_from_the_root(rust: str, python: str) -> None:
    assert python in ostrel.__all__, rust
    assert hasattr(ostrel, python), rust


def test_a_name_that_python_does_not_have_is_not_exported_under_the_rust_name() -> None:
    assert not set(ABSENT) & set(ostrel.__all__)


REACHED_THROUGH_RUST_MODULES = {
    "Bounds",
    "BoundsError",
    "ClientSecretCredentials",
    "FederationCredentials",
    "PrivateKeyJwtCredentials",
    "ReconnectBackoff",
    "ReportedError",
    "CallIdError",
    "AuthorityUnreadableError",
    "AuthorityUnusableError",
    "CompletionResponse",
}


def test_the_names_rust_reaches_through_its_public_modules_are_exported_from_the_root() -> None:
    assert REACHED_THROUGH_RUST_MODULES - set(ostrel.__all__) == set()


def test_the_response_of_a_completion_is_not_the_reply_of_a_handler() -> None:
    handlers_reply: object = ostrel.Response
    assert ostrel.CompletionResponse is not handlers_reply
    assert ostrel.CompletionResponse in typing.get_args(ostrel.Completion)
    assert ostrel.Response in typing.get_args(ostrel.Handled)


@pytest.mark.parametrize(
    ("name", "home"),
    [
        ("CompletionResponse", outcome.Response),
        ("TokenError", token.TokenError),
        ("CallFailed", outcome.CallFailed),
        ("RpcFailed", gateway_rpcs.RpcFailed),
        ("ConfigError", config.ConfigError),
    ],
)
def test_a_name_of_the_root_is_the_class_of_its_home_module(name: str, home: object) -> None:
    assert getattr(ostrel, name) is home
