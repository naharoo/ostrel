from __future__ import annotations

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder.registration import (
    DEFAULT_DRAIN_TIMEOUT,
    REG_REF,
    Draft,
    Registration,
    RegistrationError,
    RegistrationFault,
)
from support import session_frames as s
from support.handlers_kit import CANCEL, CREATE, DESCRIPTOR, HASH, QUOTE, handlers


def refused(draft: Draft, *ops: str) -> RegistrationError:
    with pytest.raises(RegistrationError) as caught:
        Registration.of(draft, handlers(*ops))
    return caught.value


def test_the_registration_of_a_draft_serves_every_op_of_its_handlers_in_op_id_order() -> None:
    registration = Registration.of(Draft(group="orders", capacity=4), handlers(CREATE, CANCEL))
    assert registration.ops == [CANCEL, CREATE]
    assert registration.contract == "acme.orders.v1"
    assert registration.group == "orders"
    assert registration.capacity.get() == 4
    assert registration.drain_timeout == DEFAULT_DRAIN_TIMEOUT == 30.0


def test_only_narrows_the_ops_to_those_named_in_op_id_order() -> None:
    draft = Draft(group="orders", capacity=1, only=[CREATE, CANCEL])
    registration = Registration.of(draft, handlers(CREATE, CANCEL, "acme.orders.v1.Orders/Amend"))
    assert registration.ops == [CANCEL, CREATE]


ORDERED = ["a.v1.Svc/Z", "a.v1.Svc2/A", "a.v1.zed/M"]
"""In `OpId` order within one contract: service, then method, as the explicit sort by `op_key`
puts them, the order Rust's derived `Ord` of `OpId` gives."""


def test_only_in_an_order_neither_sorted_nor_reversed_is_sent_in_op_id_order() -> None:
    scrambled = [ORDERED[2], ORDERED[0], ORDERED[1]]
    draft = Draft(group="g", capacity=1, only=scrambled)
    registration = Registration.of(draft, handlers(*ORDERED))
    assert registration.ops == ORDERED
    assert list(registration.to_wire(None).ops) == ORDERED


def test_without_only_every_op_is_sent_in_op_id_order() -> None:
    scrambled = [ORDERED[2], ORDERED[1], ORDERED[0]]
    registration = Registration.of(Draft(group="g", capacity=1), handlers(*scrambled))
    assert list(registration.to_wire(None).ops) == ORDERED


def test_the_register_frame_carries_everything_the_node_checks() -> None:
    draft = Draft(group="orders", capacity=4, labels=[("zone", "a")], drain_timeout=5.0)
    registration = Registration.of(draft, handlers(CREATE))
    assert registration.to_wire(None) == pb.Register(
        reg_ref=REG_REF,
        group="orders",
        ops=[CREATE],
        capacity=4,
        descriptor_set=DESCRIPTOR,
        descriptor_hash=HASH,
        labels={"zone": "a"},
    )
    assert registration.drain_timeout == 5.0
    assert registration.labels.as_map() == {"zone": "a"}


def test_a_registration_the_node_held_is_named_by_its_id() -> None:
    registration = Registration.of(Draft(group="orders", capacity=4), handlers(CREATE))
    assert registration.to_wire(s.REG).reg_id == s.REG
    assert REG_REF == "registration"


def test_a_draft_names_no_group_unless_told() -> None:
    error = refused(Draft(capacity=1), CREATE)
    assert error.fault is RegistrationFault.GROUP_MISSING
    assert str(error) == "a responder serves in a group, and none was named"


def test_a_group_that_is_no_group_name_is_refused_with_why() -> None:
    error = refused(Draft(group="Orders", capacity=1), CREATE)
    assert error.fault is RegistrationFault.GROUP
    assert str(error) == (
        "`Orders` is no group name: group name must start with a lowercase ASCII letter or digit,"
        " found 'O'"
    )


def test_a_draft_names_no_capacity_unless_told() -> None:
    error = refused(Draft(group="orders"), CREATE)
    assert error.fault is RegistrationFault.CAPACITY_MISSING
    assert str(error) == "a responder needs a capacity, and none was set"


def test_a_capacity_of_zero_is_refused() -> None:
    error = refused(Draft(group="orders", capacity=0), CREATE)
    assert error.fault is RegistrationFault.CAPACITY
    assert str(error) == "the capacity is no capacity: a capacity of zero serves no invocation"


def test_only_that_names_no_op_is_refused() -> None:
    error = refused(Draft(group="orders", capacity=1, only=[]), CREATE)
    assert error.fault is RegistrationFault.OPS_EMPTY
    assert str(error) == "`only` names no op"


def test_only_that_names_text_that_is_no_op_id_is_refused() -> None:
    error = refused(Draft(group="orders", capacity=1, only=["nope"]), CREATE)
    assert error.fault is RegistrationFault.OP_UNREADABLE
    assert str(error) == "`nope` is no op id"


def test_only_that_names_an_op_without_a_handler_is_refused() -> None:
    error = refused(Draft(group="orders", capacity=1, only=[CANCEL]), CREATE)
    assert error.fault is RegistrationFault.OP_NOT_HANDLED
    assert str(error) == f"the handlers serve no op `{CANCEL}`"


def test_only_that_names_an_op_twice_is_refused() -> None:
    error = refused(Draft(group="orders", capacity=1, only=[CREATE, CREATE]), CREATE)
    assert error.fault is RegistrationFault.OP_LISTED_TWICE
    assert str(error) == f"`only` names the op `{CREATE}` twice"


def test_ops_of_two_contracts_cannot_be_one_registration() -> None:
    error = refused(Draft(group="orders", capacity=1), CREATE, QUOTE)
    assert error.fault is RegistrationFault.OPS_OF_TWO_CONTRACTS
    assert str(error) == (
        "the ops of one registration belong to two contracts, `acme.orders.v1` and `acme.quotes.v1`"
    )


def test_labels_the_node_would_refuse_are_refused_first() -> None:
    error = refused(Draft(group="orders", capacity=1, labels=[("", "x")]), CREATE)
    assert error.fault is RegistrationFault.LABELS
    assert str(error) == "an instance label has no name"


def test_the_group_is_checked_before_the_capacity_and_the_capacity_before_the_ops() -> None:
    assert refused(Draft(group="Bad"), CREATE).fault is RegistrationFault.GROUP
    assert refused(Draft(group="ok", only=[]), CREATE).fault is RegistrationFault.CAPACITY_MISSING
