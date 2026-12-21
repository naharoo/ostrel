"""A call holds the user token it is made on behalf of, which no printed form shows."""

from __future__ import annotations

from ostrel.call import prepare
from support.streams import REQUEST, watch_op

TOKEN = "eyJ-user-token-secret"  # noqa: S105


def call_of_a_user() -> object:
    return prepare(watch_op(), REQUEST, {"on_behalf_of": TOKEN}, 0.0)


def test_a_call_prints_no_user_token_by_str_repr_or_in_a_container() -> None:
    call = call_of_a_user()
    for shown in (str(call), repr(call), repr([call]), f"{call!r}", str({"call": call})):
        assert TOKEN not in shown
        assert "on_behalf_of" not in shown


def test_the_header_of_a_call_still_carries_the_user_token() -> None:
    call = prepare(watch_op(), REQUEST, {"on_behalf_of": TOKEN}, 0.0)
    assert call.header().on_behalf_of == TOKEN


def test_a_stream_prints_no_user_token() -> None:
    from support.streams import chat_op  # noqa: PLC0415

    class Gateway:
        def now(self) -> float:
            return 0.0

    from ostrel.client import Ostrel  # noqa: PLC0415

    stream = Ostrel(Gateway()).channel(chat_op(), on_behalf_of=TOKEN)  # type: ignore[arg-type]
    assert TOKEN not in repr(stream)
    assert TOKEN not in str(stream)
