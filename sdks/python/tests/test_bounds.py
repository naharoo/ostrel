"""The bounds of a client's connections and of the attempts it makes on them."""

from __future__ import annotations

import pytest

from ostrel.bounds import Bounds, BoundsError


def test_the_defaults_are_what_the_protocol_of_a_client_has_always_used() -> None:
    bounds = Bounds()
    assert (bounds.connect, bounds.attempt) == (10.0, 10.0)
    assert (bounds.session_open_start, bounds.session_open_cap) == (2.0, 10.0)
    assert bounds.max_decoding_message_bytes == 32 * 1024 * 1024
    bounds.check()


def test_a_bound_is_changed_by_a_copy_and_leaves_the_others() -> None:
    bounds = Bounds().with_connect(3.0).with_attempt(4.0).with_session_open(1.0, 5.0)
    assert (bounds.connect, bounds.attempt) == (3.0, 4.0)
    assert (bounds.session_open_start, bounds.session_open_cap) == (1.0, 5.0)
    assert bounds.with_max_decoding_message_bytes(7).max_decoding_message_bytes == 7
    assert Bounds().connect == 10.0


@pytest.mark.parametrize(
    ("bounds", "name"),
    [
        (Bounds(connect=0.0), "connect"),
        (Bounds(attempt=0.0), "attempt"),
        (Bounds(session_open_start=0.0), "session opening start"),
        (Bounds(session_open_cap=0.0, session_open_start=0.0), "session opening start"),
        (Bounds(max_decoding_message_bytes=0), "decoding limit"),
        (Bounds(connect=-1.0), "connect"),
    ],
)
def test_a_bound_that_is_nothing_is_refused_by_name(bounds: Bounds, name: str) -> None:
    with pytest.raises(BoundsError) as raised:
        bounds.check()
    assert name in str(raised.value)


def test_a_session_opening_that_waits_longer_than_its_cap_is_refused() -> None:
    with pytest.raises(BoundsError, match="longer than"):
        Bounds(session_open_start=11.0, session_open_cap=10.0).check()
    Bounds(session_open_start=10.0, session_open_cap=10.0).check()


def test_a_bound_that_is_not_a_number_of_seconds_is_refused() -> None:
    with pytest.raises(BoundsError):
        Bounds(connect=float("nan")).check()
    with pytest.raises(BoundsError):
        Bounds(attempt=float("inf")).check()
