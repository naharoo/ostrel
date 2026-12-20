from __future__ import annotations

from ostrel.responder.item_credit import ItemCredit

U64_MAX = 2**64 - 1
U32_MAX = 2**32 - 1


def test_an_item_is_taken_when_one_item_and_its_bytes_are_left_and_both_are_used() -> None:
    credit = ItemCredit(2, 10)

    assert credit.try_take(4) is True

    assert credit == ItemCredit(1, 6)


def test_an_item_of_exactly_the_bytes_left_is_taken_and_one_byte_more_is_not() -> None:
    credit = ItemCredit(2, 5)
    assert credit.try_take(6) is False
    assert credit == ItemCredit(2, 5)

    assert credit.try_take(5) is True

    assert credit == ItemCredit(1, 0)


def test_an_item_is_refused_when_no_item_is_left_whatever_the_bytes() -> None:
    credit = ItemCredit(0, 1_000)

    assert credit.try_take(1) is False
    assert credit == ItemCredit(0, 1_000)


def test_an_empty_item_costs_one_item_and_no_bytes() -> None:
    credit = ItemCredit(1, 0)

    assert credit.try_take(0) is True

    assert credit == ItemCredit(0, 0)
    assert credit.try_take(0) is False


def test_what_the_node_grants_is_added_to_what_is_left() -> None:
    credit = ItemCredit(1, 2)

    credit.add(3, 40)

    assert credit == ItemCredit(4, 42)


def test_a_grant_that_overflows_saturates_instead_of_growing_past_what_the_wire_holds() -> None:
    credit = ItemCredit(U64_MAX - 1, U64_MAX - 1)

    credit.add(U32_MAX, 5)

    assert credit == ItemCredit(U64_MAX, U64_MAX)


def test_a_grant_that_fits_below_the_ceiling_is_added_exactly() -> None:
    credit = ItemCredit(1, U64_MAX - 1)

    credit.add(U32_MAX, 1)

    assert credit == ItemCredit(U32_MAX + 1, U64_MAX)
