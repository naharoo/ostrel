from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

from ostrel.responder.ids import AttemptRef
from ostrel.responder.registration import Draft, RegistrationError, RegistrationFault
from ostrel.responder.registrations import ChargeError, ChargeFault, Registrations
from ostrel.timing import Moment
from support import session_frames as s
from support.handlers_kit import CANCEL, CREATE, QUOTE, handlers

if TYPE_CHECKING:
    from ostrel.responder.handlers import Handlers

REG, OTHER_REG = s.REG, s.OTHER_REG
FIRST = AttemptRef(s.CALL, "", 1)
SECOND = AttemptRef(s.OTHER_CALL, "", 1)
THIRD = AttemptRef(s.THIRD_CALL, "", 1)


def draft(group: str = "orders", capacity: int = 2, **more: object) -> Draft:
    return Draft(group=group, capacity=capacity, **more)  # type: ignore[arg-type]


def two() -> Registrations:
    return Registrations.of(
        [(draft("orders"), handlers(CREATE)), (draft("quotes", 3), handlers(QUOTE))]
    )


def confirmed_two() -> Registrations:
    held = two()
    held.fresh_registers()
    held.confirm("registration", REG)
    held.confirm("registration-1", OTHER_REG)
    return held


def refused(declared: list[tuple[Draft, Handlers]]) -> RegistrationError:
    with pytest.raises(RegistrationError) as caught:
        Registrations.of(declared)
    return caught.value


def test_the_registers_of_a_node_that_holds_nothing_are_all_of_them_by_reference() -> None:
    held = two()
    assert len(held) == 2
    registers = held.fresh_registers()
    assert [(r.reg_ref, r.group, r.reg_id) for r in registers] == [
        ("registration", "orders", ""),
        ("registration-1", "quotes", ""),
    ]


def test_a_fault_in_a_registration_names_its_place_and_its_group() -> None:
    error = refused([(draft(), handlers(CREATE)), (draft("quotes", 0), handlers(QUOTE))])
    assert error.fault is RegistrationFault.IN_REGISTRATION
    assert error.position == 2
    assert error.group == "quotes"
    assert str(error) == (
        "registration 2 (group `quotes`): the capacity is no capacity:"
        " a capacity of zero serves no invocation"
    )
    assert error.source is not None
    assert error.source.fault is RegistrationFault.CAPACITY


def test_a_registration_with_no_group_is_named_by_its_place_alone() -> None:
    error = refused([(Draft(capacity=1), handlers(CREATE))])
    assert error.group is None
    assert str(error) == "registration 1: a responder serves in a group, and none was named"


def test_one_contract_twice_in_a_group_is_refused_naming_both_places() -> None:
    error = refused([(draft(), handlers(CREATE)), (draft(), handlers(CANCEL))])
    assert error.fault is RegistrationFault.REGISTRATION_REPEATED
    assert str(error) == (
        "the contract `acme.orders.v1` is registered twice in the group `orders`,"
        " by registrations 1 and 2"
    )


def test_one_contract_in_two_groups_is_two_registrations() -> None:
    held = Registrations.of([(draft("a"), handlers(CREATE)), (draft("b"), handlers(CREATE))])
    assert len(held) == 2


def test_two_contracts_in_one_group_are_two_registrations() -> None:
    held = Registrations.of([(draft(), handlers(CREATE)), (draft(), handlers(QUOTE))])
    assert len(held) == 2


def test_the_node_confirms_a_registration_by_the_reference_it_was_asked_under() -> None:
    held = two()
    held.fresh_registers()
    assert held.confirm("registration-1", OTHER_REG) == 1
    assert held.confirm("nowhere", REG) is None
    assert held.confirm("registration-2", REG) is None
    assert not held.all_confirmed()
    assert held.confirm("registration", REG) == 0
    assert held.all_confirmed()
    assert held.reg_ids() == [REG, OTHER_REG]
    assert held.confirmed_ids() == [REG, OTHER_REG]
    assert held.holds(REG)
    assert not held.holds(s.SESSION)


def test_a_resume_names_the_registrations_it_holds_and_asks_for_the_rest() -> None:
    held = confirmed_two()
    held.new_session()
    assert [r.reg_id for r in held.resumed()] == [REG, OTHER_REG]
    assert held.unbound_registers() == []
    assert held.confirmed_ids() == []
    assert held.reg_ids() == [REG, OTHER_REG]
    assert held.holds(REG)
    fresh = held.fresh_registers()
    assert [r.reg_id for r in fresh] == ["", ""]
    assert held.resumed() == []
    assert len(held.unbound_registers()) == 2


def test_a_registration_the_resumed_node_does_not_hold_is_asked_for_again() -> None:
    held = two()
    held.fresh_registers()
    held.confirm("registration", REG)
    held.new_session()
    assert [r.reg_ref for r in held.resumed()] == ["registration"]
    assert [r.reg_ref for r in held.unbound_registers()] == ["registration-1"]


def test_nothing_is_granted_until_the_node_holds_every_registration() -> None:
    held = two()
    held.fresh_registers()
    held.confirm("registration", REG)
    assert held.grants([]) == []
    held.confirm("registration-1", OTHER_REG)
    assert held.grants([]) == [(REG, 2), (OTHER_REG, 3)]
    assert held.grants([]) == []


def test_a_new_session_is_granted_the_whole_capacity_again() -> None:
    held = confirmed_two()
    held.grants([])
    held.new_session()
    assert held.grants([]) == []
    held.confirm("registration", REG)
    held.confirm("registration-1", OTHER_REG)
    assert held.grants([]) == [(REG, 2), (OTHER_REG, 3)]


def test_an_attempt_counts_against_the_registration_that_took_it() -> None:
    held = confirmed_two()
    held.grants([])
    assert held.charge(REG, FIRST) == 0
    assert held.charge(OTHER_REG, SECOND) == 1
    assert held.grants([FIRST, SECOND]) == []
    assert held.grants([SECOND]) == [(REG, 1)]
    assert held.owned_by([1], SECOND)
    assert not held.owned_by([0], SECOND)
    assert not held.owned_by([0], FIRST)
    assert not held.owned_by([1], THIRD)


def test_the_owner_of_an_attempt_is_released_when_the_attempt_is_no_longer_in_flight() -> None:
    held = confirmed_two()
    held.grants([])
    held.charge(REG, FIRST)
    held.charge(OTHER_REG, SECOND)
    held.grants([FIRST, SECOND])
    assert held.owned_by([0], FIRST)
    assert held.owned_by([1], SECOND)

    held.grants([SECOND])

    assert not held.owned_by([0], FIRST)
    assert held.owned_by([1], SECOND)


def test_an_invocation_that_names_no_registration_goes_to_the_only_one() -> None:
    held = Registrations.of([(draft(), handlers(CREATE))])
    held.fresh_registers()
    held.confirm("registration", REG)
    held.grants([])
    assert held.charge(None, FIRST) == 0
    assert held.owned_by([0], FIRST)


def test_an_invocation_with_no_attempt_is_charged_to_no_attempt() -> None:
    held = Registrations.of([(draft(), handlers(CREATE))])
    held.fresh_registers()
    held.confirm("registration", REG)
    held.grants([])
    assert held.charge(REG, None) == 0
    assert not held.owned_by([0], FIRST)


def test_an_invocation_that_names_no_registration_of_several_cannot_be_routed() -> None:
    held = confirmed_two()
    held.grants([])
    with pytest.raises(ChargeError) as refused_charge:
        held.charge(None, FIRST)
    assert refused_charge.value.fault is ChargeFault.UNROUTABLE
    assert str(refused_charge.value) == (
        "the invocation names no registration, and the responder holds several"
    )


def test_an_invocation_that_names_a_registration_not_held_is_refused_by_id() -> None:
    held = confirmed_two()
    held.grants([])
    with pytest.raises(ChargeError) as refused_charge:
        held.charge("r_0192e0a0-7b3c-7000-8000-0000000000ff", FIRST)
    assert refused_charge.value.fault is ChargeFault.UNKNOWN
    assert str(refused_charge.value) == (
        "the invocation names `r_0192e0a0-7b3c-7000-8000-0000000000ff`,"
        " which this responder does not hold"
    )


def test_a_registration_the_node_has_not_confirmed_in_this_session_cannot_be_charged() -> None:
    held = confirmed_two()
    held.grants([])
    held.new_session()
    with pytest.raises(ChargeError) as refused_charge:
        held.charge(REG, FIRST)
    assert refused_charge.value.fault is ChargeFault.UNKNOWN


def test_an_invocation_beyond_the_credits_granted_is_refused() -> None:
    held = Registrations.of([(draft(capacity=1), handlers(CREATE))])
    held.fresh_registers()
    held.confirm("registration", REG)
    held.grants([])
    held.charge(REG, FIRST)
    with pytest.raises(ChargeError) as refused_charge:
        held.charge(REG, SECOND)
    assert refused_charge.value.fault is ChargeFault.UNREQUESTED
    assert str(refused_charge.value) == (
        "the node sent an invocation the responder granted no credit for"
    )
    assert not held.owned_by([0], SECOND)


def test_the_handler_of_an_op_is_the_one_of_the_registration_that_serves_it() -> None:
    held = two()
    assert held.handler(0, CREATE) is not None
    assert held.handler(0, QUOTE) is None
    assert held.handler(1, QUOTE) is not None
    assert held.handler(2, QUOTE) is None


def test_only_narrows_the_handlers_a_registration_serves() -> None:
    held = Registrations.of([(draft(only=[CREATE]), handlers(CREATE, CANCEL))])
    assert held.handler(0, CREATE) is not None
    assert held.handler(0, CANCEL) is None


def test_each_registration_drains_for_its_own_timeout_the_responder_waits_for_the_longest() -> None:
    held = Registrations.of(
        [
            (draft("a", drain_timeout=5.0), handlers(CREATE)),
            (draft("b", drain_timeout=20.0), handlers(QUOTE)),
        ]
    )
    assert held.drain_deadlines(Moment(0) + 100.0) == [
        (0, Moment(0) + 105.0),
        (1, Moment(0) + 120.0),
    ]
    assert held.longest_drain_timeout() == 20.0


def test_the_registration_a_node_refused_is_found_by_its_reference() -> None:
    held = two()
    assert held.refused("registration-1") == ("acme.quotes.v1", "quotes")
    assert held.refused("registration") == ("acme.orders.v1", "orders")
    assert held.refused("nowhere") is None
    assert held.refused("registration-7") is None


def test_the_group_of_a_registration_is_found_by_its_place() -> None:
    held = two()
    assert held.group(1) == "quotes"
    assert held.group(2) is None
