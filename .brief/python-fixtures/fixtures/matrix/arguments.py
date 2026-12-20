"""The command line both fixtures agree on, read without a dependency."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Final

from matrix.script import EXCHANGES

ENDPOINT: Final = "--endpoint"
CLIENT_ID: Final = "--client-id"
SECRET: Final = "--secret"
GROUP: Final = "--group"
EXCHANGE: Final = "--exchange"


class UnusableArguments(ValueError):
    """What a fixture was given that it cannot serve or call with."""


@dataclass(frozen=True)
class ResponderArguments:
    endpoint: str
    client_id: str
    secret: str
    group: str

    @classmethod
    def parse(cls, given: list[str]) -> ResponderArguments:
        read = _named(given, (ENDPOINT, CLIENT_ID, SECRET, GROUP))
        return cls(
            endpoint=read[ENDPOINT],
            client_id=read[CLIENT_ID],
            secret=read[SECRET],
            group=read[GROUP],
        )


@dataclass(frozen=True)
class CallerArguments:
    endpoint: str
    client_id: str
    secret: str
    exchange: str

    @classmethod
    def parse(cls, given: list[str]) -> CallerArguments:
        read = _named(given, (ENDPOINT, CLIENT_ID, SECRET, EXCHANGE))
        exchange = read[EXCHANGE]
        if exchange not in EXCHANGES:
            raise UnusableArguments(f"`{exchange}` is no exchange of the matrix")
        return cls(
            endpoint=read[ENDPOINT],
            client_id=read[CLIENT_ID],
            secret=read[SECRET],
            exchange=exchange,
        )


def _named(given: list[str], wanted: tuple[str, ...]) -> dict[str, str]:
    read: dict[str, str] = {}
    rest = list(given)
    while rest:
        name = rest.pop(0)
        if name not in wanted:
            raise UnusableArguments(f"`{name}` is no argument of this fixture")
        if not rest:
            raise UnusableArguments(f"`{name}` was given no value")
        read[name] = rest.pop(0)
    missing = [name for name in wanted if name not in read]
    if missing:
        raise UnusableArguments(f"these arguments are missing: {' '.join(missing)}")
    return read
