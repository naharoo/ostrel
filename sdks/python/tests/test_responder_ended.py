from __future__ import annotations

from ostrel.outcome import RpcCode
from ostrel.responder.ended import (
    Closed,
    EndedBroken,
    EndSession,
    RegistrationLost,
    Rpc,
    Silent,
    Stalled,
)


def test_every_way_a_session_breaks_says_what_happened() -> None:
    assert str(Rpc(RpcCode.UNAVAILABLE, "gone")) == "the node ended the session UNAVAILABLE: gone"
    assert str(Closed()) == "the node closed the session"
    assert str(Silent(30.0)) == "the node sent no frame for 30s, so it is gone"
    assert str(Stalled()) == "the node stopped reading the session"
    assert str(RegistrationLost()) == "the node no longer holds the registration"


def test_ending_a_session_carries_how_it_ended() -> None:
    ending = EndSession(EndedBroken(Stalled()))
    assert ending.ended == EndedBroken(Stalled())
    assert str(ending) == "the node stopped reading the session"
