from __future__ import annotations

import pytest

from ostrel.responder.credits import Capacity, CapacityError, Credits, CreditsError


def test_a_capacity_is_a_positive_count() -> None:
    assert Capacity(4).get() == 4
    assert Capacity(2**32 - 1).get() == 2**32 - 1


@pytest.mark.parametrize(
    ("count", "message"),
    [
        (0, "a capacity of zero serves no invocation"),
        (-1, "a capacity of -1 is no count of invocations"),
        (2**32, "a capacity of 4294967296 is no count of invocations"),
    ],
)
def test_a_capacity_that_is_zero_or_no_count_is_refused(count: int, message: str) -> None:
    with pytest.raises(CapacityError) as refused:
        Capacity(count)
    assert str(refused.value) == message


def test_the_first_grant_is_the_whole_capacity_and_a_second_grants_nothing() -> None:
    held = Credits(Capacity(4))
    assert held.next_grant(0) == 4
    assert held.next_grant(0) is None


def test_attempts_in_flight_use_the_capacity_the_grant_leaves() -> None:
    held = Credits(Capacity(4))
    assert held.next_grant(1) == 3


def test_a_claimed_invocation_frees_a_credit_to_grant_again_once_its_attempt_ends() -> None:
    held = Credits(Capacity(2))
    assert held.next_grant(0) == 2
    held.invoked()
    assert held.next_grant(1) is None
    assert held.next_grant(0) == 1


def test_more_in_flight_than_the_capacity_grants_nothing_and_never_a_negative() -> None:
    held = Credits(Capacity(2))
    assert held.next_grant(5) is None
    assert held.next_grant(0) == 2


def test_an_invocation_nobody_granted_a_credit_for_is_refused() -> None:
    held = Credits(Capacity(2))
    with pytest.raises(CreditsError) as refused:
        held.invoked()
    assert str(refused.value) == "the node sent an invocation the responder granted no credit for"


def test_a_new_session_holds_no_credit_until_it_is_granted_some() -> None:
    held = Credits(Capacity(3))
    held.next_grant(0)
    held.new_session()
    with pytest.raises(CreditsError):
        held.invoked()
    assert held.next_grant(0) == 3
