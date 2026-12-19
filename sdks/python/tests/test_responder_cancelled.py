from __future__ import annotations

import pytest

from ostrel.outcome import OutcomeCode
from ostrel.responder.cancelled import (
    Cancelled,
    DeadlinePassed,
    DrainTimeout,
    Gone,
    Requested,
    SessionLost,
    StreamEnded,
)


@pytest.mark.parametrize(
    ("why", "name", "text"),
    [
        (Requested(""), "requested", "the call was cancelled"),
        (Requested("no longer needed"), "requested", "the call was cancelled: no longer needed"),
        (DeadlinePassed(), "deadline_passed", "the attempt's deadline passed"),
        (Gone(), "gone", "the attempt has ended on the node"),
        (DrainTimeout(), "drain_timeout", "the responder's drain timeout passed"),
        (
            StreamEnded(OutcomeCode.STREAM_INTERRUPTED, ""),
            "stream_ended",
            "the node ended the stream: STREAM_INTERRUPTED",
        ),
        (
            StreamEnded(OutcomeCode.DEADLINE_EXCEEDED, "IDLE"),
            "stream_ended",
            "the node ended the stream: DEADLINE_EXCEEDED (IDLE)",
        ),
        (SessionLost(), "session_lost", "the session that carried the stream was lost"),
    ],
)
def test_every_way_an_attempt_is_stopped_says_why_in_a_name_and_in_words(
    why: Cancelled, name: str, text: str
) -> None:
    assert why.name == name
    assert str(why) == text
