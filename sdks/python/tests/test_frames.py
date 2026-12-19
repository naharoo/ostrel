"""A GOAWAY is taken off the byte stream before the HTTP/2 library sees it.

The library closes its whole connection state on a GOAWAY and then rejects the response of every
call still in flight, which would turn a polite request to move into a failure of calls that would
succeed.
"""

from __future__ import annotations

import hyperframe.frame

from ostrel._frames import GoawayFilter

SETTINGS = hyperframe.frame.SettingsFrame(0).serialize()
PING = hyperframe.frame.PingFrame(0, b"12345678").serialize()
GOAWAY = hyperframe.frame.GoAwayFrame(
    0, last_stream_id=3, error_code=0, additional_data=b"bye"
).serialize()


def test_frames_that_are_no_goaway_pass_through_unchanged() -> None:
    filtered = GoawayFilter()
    assert filtered.feed(SETTINGS + PING) == (SETTINGS + PING, False)


def test_a_goaway_between_frames_is_dropped_and_reported() -> None:
    filtered = GoawayFilter()
    assert filtered.feed(SETTINGS + GOAWAY + PING) == (SETTINGS + PING, True)


def test_a_goaway_split_across_reads_is_reported_once_it_is_whole() -> None:
    filtered = GoawayFilter()
    assert filtered.feed(SETTINGS + GOAWAY[:4]) == (SETTINGS, False)
    assert filtered.feed(GOAWAY[4:12]) == (b"", False)
    assert filtered.feed(GOAWAY[12:] + PING) == (PING, True)


def test_a_frame_split_inside_its_header_is_held_until_it_is_whole() -> None:
    filtered = GoawayFilter()
    assert filtered.feed(PING[:5]) == (b"", False)
    assert filtered.feed(PING[5:]) == (PING, False)


def test_a_goaway_report_is_made_once_per_goaway() -> None:
    filtered = GoawayFilter()
    assert filtered.feed(GOAWAY)[1] is True
    assert filtered.feed(PING)[1] is False
