"""What a caller may still send on a streaming call: the items and bytes the node granted."""

from __future__ import annotations

from ostrel.streaming import Credit


def test_a_credit_covers_an_item_when_it_has_an_item_and_the_bytes_for_it() -> None:
    credit = Credit(2, 10)
    assert credit.try_take(6)
    assert credit.try_take(4)
    assert not credit.try_take(0)


def test_a_credit_that_does_not_cover_an_item_is_left_as_it_was() -> None:
    credit = Credit(3, 5)
    assert not credit.try_take(6)
    assert (credit.items, credit.bytes) == (3, 5)
    assert credit.try_take(5)
    assert (credit.items, credit.bytes) == (2, 0)


def test_an_empty_item_costs_one_item_and_no_bytes() -> None:
    credit = Credit(1, 0)
    assert credit.try_take(0)
    assert not credit.try_take(0)


def test_no_item_is_covered_by_bytes_alone() -> None:
    credit = Credit(0, 100)
    assert not credit.try_take(1)


def test_what_the_node_grants_is_added_to_what_is_left() -> None:
    credit = Credit(0, 0)
    credit.add(1, 4)
    assert credit.try_take(4)
    assert not credit.try_take(0)


def test_a_grant_that_overflows_the_wire_types_saturates() -> None:
    credit = Credit(2**32 - 1, 2**64 - 1)
    credit.add(2**32 - 1, 2**64 - 1)
    assert (credit.items, credit.bytes) == (2**32 - 1, 2**64 - 1)
    assert credit.try_take(2**64 - 1)
    assert not credit.try_take(1)
