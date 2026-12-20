"""A call as the gateway is asked for it: what an op, a request and options make of it."""

from __future__ import annotations

import re

import pytest

from ostrel.call import (
    CallIdError,
    CancelReasonError,
    call_id,
    cancel_reason,
    prepare,
)
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.ops import KeyField
from ostrel.outcome import CallFailed, Executed, OutcomeCode, RejectReason
from support.ops import HASH, OP, keyed_by_request, op_of

REQUEST = pb.Item(seq=1, payload=b"k")
WALL = 1_700_000_000.0


def refused(op: object, request: pb.Item = REQUEST, **options: object) -> CallFailed:
    with pytest.raises(CallFailed) as raised:
        prepare(op, request, options, WALL)  # type: ignore[arg-type]
    assert (raised.value.code, raised.value.executed) == (OutcomeCode.REJECTED, Executed.NO)
    assert raised.value.reject_reason is RejectReason.INVALID_ARGUMENT
    assert raised.value.interruption is not None
    return raised.value


def test_a_plain_call_names_its_op_and_carries_the_request_and_the_contract_it_was_made_for() -> (
    None
):
    header = prepare(op_of(), REQUEST, {}, WALL).header()
    assert header.op == OP
    assert header.payload == REQUEST.SerializeToString()
    assert header.type_name == "acme.orders.v1.CreateRequest"
    assert header.descriptor_hash == HASH
    assert (header.on_behalf_of, header.idempotency_key, header.target_group) == ("", "", "")
    assert not header.HasField("timeout")
    assert dict(header.metadata) == {}


def test_every_call_gets_a_request_id_of_its_own_that_is_a_version_seven_uuid() -> None:
    first = prepare(op_of(), REQUEST, {}, WALL).header().client_request_id
    second = prepare(op_of(), REQUEST, {}, WALL).header().client_request_id
    pattern = r"[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}"
    assert re.fullmatch(pattern, first)
    assert first != second
    assert first[:8] == f"{int(WALL * 1000):012x}"[:8]


def test_the_options_of_a_call_travel_in_its_header() -> None:
    header = prepare(
        op_of(targets_group=True),
        REQUEST,
        {
            "on_behalf_of": "user-token",
            "timeout": 2.5,
            "target_group": "eu-1",
            "metadata": {"tenant": "a", "x.y_z-1": "b"},
        },
        WALL,
    ).header()
    assert header.on_behalf_of == "user-token"
    assert (header.timeout.seconds, header.timeout.nanos) == (2, 500_000_000)
    assert header.target_group == "eu-1"
    assert dict(header.metadata) == {"tenant": "a", "x.y_z-1": "b"}


def test_a_key_named_for_an_op_that_takes_it_from_the_header_is_sent_as_it_is() -> None:
    call = prepare(op_of(keying="header"), REQUEST, {"idempotency_key": "k-1"}, WALL)
    assert call.header().idempotency_key == "k-1"
    assert call.is_keyed is False


@pytest.mark.parametrize("keying", [None, "request"])
def test_a_key_named_for_an_op_that_does_not_take_it_from_the_header_is_refused_before_it_is_sent(
    keying: str | None,
) -> None:
    op = keyed_by_request() if keying else op_of()
    failure = refused(op, idempotency_key="k-1")
    assert failure.detail == (
        "the sdk refused the request before sending it: "
        f"the op `{OP}` takes no idempotency key in the header of a call"
    )


@pytest.mark.parametrize("keying", ["header", "generated"])
def test_a_key_that_is_named_and_empty_is_refused_before_it_is_sent(keying: str) -> None:
    failure = refused(op_of(keying=keying), idempotency_key="")
    assert failure.detail.endswith(f"the idempotency key of `{OP}` is empty")


def test_a_group_named_for_an_op_that_does_not_target_one_is_refused_before_it_is_sent() -> None:
    failure = refused(op_of(), target_group="eu-1")
    assert failure.detail.endswith(f"the op `{OP}` takes no target group")


@pytest.mark.parametrize(
    ("group", "reason"),
    [
        ("", "group name is empty"),
        ("a" * 64, "group name is 64 bytes long, longer than 63"),
        ("Eu", "group name must start with a lowercase ASCII letter or digit, found 'E'"),
        (
            "e!",
            (
                "group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, "
                "found '!' at byte 1"
            ),
        ),
    ],
)
def test_a_group_that_is_no_group_name_is_refused_before_it_is_sent(
    group: str, reason: str
) -> None:
    failure = refused(op_of(targets_group=True), target_group=group)
    assert failure.detail.endswith(f"the target group of the call is not valid: {reason}")


@pytest.mark.parametrize(
    ("user", "reason"),
    [("", "a user token is empty"), ("a b", "a user token contains whitespace")],
)
def test_a_user_token_that_cannot_travel_is_refused_before_it_is_sent(
    user: str, reason: str
) -> None:
    failure = refused(op_of(), on_behalf_of=user)
    assert failure.detail.endswith(f"the user token of the call is not valid: {reason}")


@pytest.mark.parametrize(
    ("timeout", "reason"),
    [
        (0, "a call timeout must be longer than no time at all"),
        (-1.0, "a call timeout must be longer than no time at all"),
        (
            4e11,
            "a call timeout must be short enough to travel as a protobuf duration",
        ),
        (
            float("nan"),
            "a call timeout must be longer than no time at all",
        ),
    ],
)
def test_a_timeout_that_cannot_be_a_duration_is_refused_before_it_is_sent(
    timeout: float, reason: str
) -> None:
    failure = refused(op_of(), timeout=timeout)
    assert failure.detail.endswith(f"the timeout of the call is not valid: {reason}")


@pytest.mark.parametrize(
    ("name", "reason"),
    [
        ("", "a metadata name is empty"),
        ("Tenant", "a metadata name must be lowercase"),
        ("ten ant", "a metadata name must not contain ` `"),
        ("authorization", "the name is one Ostrel keeps for itself and never forwards"),
        ("ostrel-x", "the name is one Ostrel keeps for itself and never forwards"),
        ("grpc-x", "the name is one Ostrel keeps for itself and never forwards"),
        ("traceparent", "the name is one Ostrel keeps for itself and never forwards"),
    ],
)
def test_a_metadata_name_that_cannot_travel_is_refused_before_it_is_sent(
    name: str, reason: str
) -> None:
    failure = refused(op_of(), metadata={name: "v"})
    assert failure.detail.endswith(f"the metadata name of the call is not valid: {reason}")


def test_a_request_whose_key_field_is_empty_is_refused_before_it_is_sent() -> None:
    failure = refused(keyed_by_request(), pb.Item(seq=1))
    assert failure.detail.endswith(f"the idempotency key field `payload` of `{OP}` is empty")


def test_a_call_that_delivers_at_least_once_by_a_key_in_its_request_may_be_sent_again() -> None:
    assert prepare(keyed_by_request(), REQUEST, {}, WALL).is_keyed is True


def test_a_key_in_the_request_of_an_op_that_runs_at_most_once_does_not_make_it_sent_again() -> None:
    op = op_of(keying="request", key_field=KeyField(path="payload", is_empty=lambda _r: False))
    assert prepare(op, REQUEST, {}, WALL).is_keyed is False


def test_a_call_that_requires_a_generated_key_is_given_one_that_is_kept_for_every_submission() -> (
    None
):
    op = op_of(at_least_once=True, keying="generated")
    call = prepare(op, REQUEST, {}, WALL)
    key = call.header().idempotency_key
    assert re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", key)
    assert call.header().idempotency_key == key
    assert call.is_keyed is True
    assert prepare(op, REQUEST, {}, WALL).header().idempotency_key != key


def test_a_call_that_requires_a_generated_key_keeps_the_one_its_caller_named() -> None:
    op = op_of(at_least_once=True, keying="generated")
    call = prepare(op, REQUEST, {"idempotency_key": "mine"}, WALL)
    assert call.header().idempotency_key == "mine"
    assert call.is_keyed is True


def test_a_generated_key_of_a_call_that_may_not_run_twice_is_not_made() -> None:
    call = prepare(op_of(keying="generated"), REQUEST, {}, WALL)
    assert call.header().idempotency_key == ""
    assert call.is_keyed is False


def test_a_call_that_may_be_sent_again_is_given_less_time_each_time_by_the_time_it_has_left() -> (
    None
):
    call = prepare(keyed_by_request(), REQUEST, {"timeout": 10.0}, WALL)
    assert call.timeout == 10.0
    tightened = call.with_timeout(4.25)
    assert (tightened.header().timeout.seconds, tightened.header().timeout.nanos) == (
        4,
        250_000_000,
    )
    assert tightened.is_keyed is True
    assert tightened.header().client_request_id == call.header().client_request_id


def test_a_call_that_names_no_timeout_has_none_to_tighten() -> None:
    assert prepare(op_of(), REQUEST, {}, WALL).timeout is None


def test_a_call_id_is_a_prefix_and_a_version_seven_uuid() -> None:
    text = "c_0192e0a0-7b3c-7000-8000-000000000001"
    assert call_id(text) == text


@pytest.mark.parametrize(
    ("text", "reason"),
    [
        ("", "identifier is empty"),
        ("c_0192e0a0-7b3c-7000-8000-00000000000 1", "identifier contains whitespace"),
        ("r_0192e0a0-7b3c-7000-8000-000000000001", "identifier must start with `c_`"),
        (
            "c_0192E0A0-7B3C-7000-8000-000000000001",
            "identifier must continue with a lowercase, hyphenated UUID",
        ),
        ("c_nope", "identifier must continue with a lowercase, hyphenated UUID"),
        (
            "c_0192e0a0-7b3c-4000-8000-000000000001",
            "identifier must hold a version 7 UUID, found version 4",
        ),
        ("c_0192e0a0-7b3c-7000-c000-000000000001", "identifier must hold an RFC 9562 variant UUID"),
    ],
)
def test_a_call_id_that_is_none_is_refused(text: str, reason: str) -> None:
    with pytest.raises(CallIdError, match=re.escape(reason)):
        call_id(text)


def test_a_cancel_reason_is_any_text_of_up_to_two_hundred_and_fifty_six_characters() -> None:
    assert cancel_reason("é" * 256) == "é" * 256
    with pytest.raises(
        CancelReasonError, match="a cancel reason has 257 characters, more than 256"
    ):
        cancel_reason("é" * 257)


def test_a_key_the_caller_names_on_a_marked_op_is_kept_and_makes_the_call_sent_again() -> None:
    op = op_of(at_least_once=True, keying="generated")
    call = prepare(op, REQUEST, {"idempotency_key": "k-7"}, WALL)
    assert (call.header().idempotency_key, call.is_keyed) == ("k-7", True)


def test_a_key_in_the_request_of_a_marked_op_makes_the_call_sent_again_with_no_header_key() -> None:
    op = op_of(
        at_least_once=True,
        keying="request",
        key_field=KeyField(path="payload", is_empty=lambda _r: False),
    )
    call = prepare(op, REQUEST, {}, WALL)
    assert (call.header().idempotency_key, call.is_keyed) == ("", True)


def test_a_key_the_caller_names_on_an_unmarked_op_is_sent_and_never_makes_it_sent_again() -> None:
    op = op_of(keying="header")
    call = prepare(op, REQUEST, {"idempotency_key": "k-1"}, WALL)
    assert (call.header().idempotency_key, call.is_keyed) == ("k-1", False)


def test_an_op_that_may_run_twice_with_no_key_to_send_is_not_sent_again() -> None:
    assert prepare(op_of(at_least_once=True), REQUEST, {}, WALL).is_keyed is False
