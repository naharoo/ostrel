"""The wait between two submissions: a draw over a window that doubles from 100 ms to 10 s."""

from __future__ import annotations

import pytest

from ostrel.backoff import FIRST_WINDOW, MAX_WINDOW, ReconnectBackoff


def _note(into: list[float], window: float) -> float:
    into.append(window)
    return 0.0


def test_the_window_starts_at_a_tenth_of_a_second_and_doubles_to_ten_seconds() -> None:
    windows: list[float] = []
    backoff = ReconnectBackoff(lambda window: _note(windows, window))
    for failures in range(1, 10):
        backoff.after(failures)
    assert (FIRST_WINDOW, MAX_WINDOW) == (0.1, 10.0)
    assert windows == [0.1, 0.2, 0.4, 0.8, 1.6, 3.2, 6.4, 10.0, 10.0]


def test_a_failure_count_so_large_that_the_window_overflows_is_the_longest_window() -> None:
    seen: list[float] = []
    ReconnectBackoff(lambda window: _note(seen, window)).after(10_000)
    assert seen == [10.0]


def test_what_is_drawn_is_the_wait_and_never_more_than_the_window() -> None:
    assert ReconnectBackoff(lambda window: window / 2).after(2) == pytest.approx(0.1)
    assert ReconnectBackoff(lambda window: window * 100).after(2) == 0.2


def test_the_default_draw_is_anywhere_in_the_window() -> None:
    backoff = ReconnectBackoff.uniform()
    draws = [backoff.after(3) for _ in range(200)]
    assert all(0.0 <= draw <= 0.4 for draw in draws)
    assert len(set(draws)) > 100
