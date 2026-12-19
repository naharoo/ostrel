"""What the gateway says of a call it holds: where it is in its life and how it ended."""

from __future__ import annotations

import pytest
from google.protobuf.timestamp_pb2 import Timestamp

from ostrel.call import is_op_id
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import CallState, ProtocolBroken, Response, Violation
from ostrel.snapshot import snapshot_of, time_of
from support.gateway import CALL

OP = "acme.orders.v1.Orders/Create"


def status(**fields: object) -> pb.CallStatus:
    base = pb.CallStatus(call_id=CALL, op=OP, state=pb.RUNNING)
    for name, value in fields.items():
        setattr(base, name, value)
    return base


def test_a_status_is_the_snapshot_of_a_call_with_no_result_yet() -> None:
    snapshot = snapshot_of(status(cancel_requested=True))
    assert (snapshot.call_id, snapshot.op) == (CALL, OP)
    assert snapshot.state is CallState.RUNNING
    assert snapshot.cancel_requested is True
    assert snapshot.deadline is None
    assert snapshot.completion is None


def test_a_status_with_a_deadline_and_an_outcome_carries_both() -> None:
    frame = status(state=pb.COMPLETED, payload=b"answer")
    frame.deadline.seconds = 1_700_000_060
    frame.deadline.nanos = 500_000_000
    frame.outcome.code = pb.OK
    snapshot = snapshot_of(frame)
    assert snapshot.state is CallState.COMPLETED
    assert snapshot.deadline == 1_700_000_060.5
    assert snapshot.completion == Response(b"answer")


@pytest.mark.parametrize(
    ("fields", "violation", "subject"),
    [
        ({"state": 0}, Violation.STATUS_STATE_UNREADABLE, ""),
        ({"state": 99}, Violation.STATUS_STATE_UNREADABLE, ""),
        ({"call_id": "nope"}, Violation.STATUS_CALL_NOT_A_CALL_ID, "nope"),
        ({"op": "nope"}, Violation.STATUS_OP_NOT_AN_OP_ID, "nope"),
    ],
)
def test_a_status_that_cannot_be_read_is_a_broken_protocol(
    fields: dict[str, object], violation: Violation, subject: str
) -> None:
    with pytest.raises(ProtocolBroken) as raised:
        snapshot_of(status(**fields))
    assert raised.value.violation.kind is violation
    assert raised.value.violation.subject == subject


@pytest.mark.parametrize(
    ("seconds", "nanos"), [(253_402_300_800, 0), (-62_135_596_801, 0), (1, 1_000_000_000), (1, -1)]
)
def test_a_deadline_that_is_no_point_in_time_is_a_broken_protocol(seconds: int, nanos: int) -> None:
    frame = status()
    frame.deadline.seconds = seconds
    frame.deadline.nanos = nanos
    with pytest.raises(ProtocolBroken) as raised:
        snapshot_of(frame)
    assert raised.value.violation.kind is Violation.STATUS_DEADLINE_NOT_A_TIME


def test_the_first_and_last_points_in_time_are_points_in_time() -> None:
    assert time_of(Timestamp(seconds=-62_135_596_800)) == -62_135_596_800.0
    assert time_of(Timestamp(seconds=253_402_300_799, nanos=999_999_999)) is not None


@pytest.mark.parametrize(
    "text",
    [
        "acme.orders.v1.Orders/Create",
        "a.v2beta1.S_1/_m",
        "x.y.v10alpha3.Svc/Method9",
        "p.v1.S/M",
    ],
)
def test_an_op_id_is_a_package_that_ends_in_a_major_version_a_service_and_a_method(
    text: str,
) -> None:
    assert is_op_id(text) is True


@pytest.mark.parametrize(
    "text",
    [
        "",
        "no-slash",
        "acme.v1.S/",
        "S/M",
        ".S/M",
        "acme.v1./M",
        "acme.v1.1S/M",
        "acme.v1.S/1M",
        "acme.v1.S/M-x",
        "acme.v1.S/M/N",
        "acme.orders.S/M",
        "acme..v1.S/M",
        "acme.1x.v1.S/M",
        "acme.v0.S/M",
        "acme.v01.S/M",
        "acme.v1gamma.S/M",
        "acme.v1alpha.S/M",
        "acme.v1alpha0.S/M",
        "acme.v1beta01.S/M",
        "acme.v.S/M",
    ],
)
def test_text_that_is_no_op_id_is_none(text: str) -> None:
    assert is_op_id(text) is False
