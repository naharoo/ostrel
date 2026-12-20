"""The command line both fixtures agree on, read without a dependency.

The flags are written out where they are read, as the Rust fixtures write them,
so that the words of the matrix live in one place per language.
"""

from __future__ import annotations

from dataclasses import dataclass

from matrix.script import EXCHANGES

ENDPOINT = "--endpoint"
CLIENT_ID = "--client-id"
CREDENTIAL = "--secret"
GROUP = "--group"
EXCHANGE = "--exchange"


class UnusableArgumentsError(ValueError):
    """What a fixture was given that it cannot serve or call with."""


class UnknownArgumentError(UnusableArgumentsError):
    def __init__(self, flag: str) -> None:
        super().__init__(f"`{flag}` is no argument of this fixture")


class ValuelessArgumentError(UnusableArgumentsError):
    def __init__(self, flag: str) -> None:
        super().__init__(f"`{flag}` was given no value")


class MissingArgumentsError(UnusableArgumentsError):
    def __init__(self, missing: list[str]) -> None:
        super().__init__(f"these arguments are missing: {' '.join(missing)}")


class UnknownExchangeError(UnusableArgumentsError):
    def __init__(self, exchange: str) -> None:
        super().__init__(f"`{exchange}` is no exchange of the matrix")


@dataclass(frozen=True)
class ResponderArguments:
    endpoint: str
    client_id: str
    secret: str
    group: str

    @classmethod
    def parse(cls, given: list[str]) -> ResponderArguments:
        read = _named(given, (ENDPOINT, CLIENT_ID, CREDENTIAL, GROUP))
        return cls(
            endpoint=read[ENDPOINT],
            client_id=read[CLIENT_ID],
            secret=read[CREDENTIAL],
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
        read = _named(given, (ENDPOINT, CLIENT_ID, CREDENTIAL, EXCHANGE))
        exchange = read[EXCHANGE]
        if exchange not in EXCHANGES:
            raise UnknownExchangeError(exchange)
        return cls(
            endpoint=read[ENDPOINT],
            client_id=read[CLIENT_ID],
            secret=read[CREDENTIAL],
            exchange=exchange,
        )


def _named(given: list[str], wanted: tuple[str, ...]) -> dict[str, str]:
    read: dict[str, str] = {}
    rest = list(given)
    while rest:
        flag = rest.pop(0)
        if flag not in wanted:
            raise UnknownArgumentError(flag)
        if not rest:
            raise ValuelessArgumentError(flag)
        read[flag] = rest.pop(0)
    missing = [flag for flag in wanted if flag not in read]
    if missing:
        raise MissingArgumentsError(missing)
    return read
