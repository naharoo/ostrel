"""A clock a test moves: each pause is a step of 25 ms and nothing else moves it."""

from __future__ import annotations


class ManualClock:
    def __init__(self) -> None:
        self.at = 0.0
        self.pauses = 0

    def now(self) -> float:
        return self.at

    def pause(self) -> None:
        self.pauses += 1
        self.at += 0.025
