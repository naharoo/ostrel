"""The connection the requests of a client share, and the authority it is verified against.

One connection is made when the first request needs it and again after it is lost or asked to go
away. Requests that start together wait for one dial and, if it fails, all take its failure, so that
a node that does not answer costs one bound between them and not one each.
"""

from __future__ import annotations

import asyncio
import itertools
import ssl
from dataclasses import replace
from typing import TYPE_CHECKING

from ostrel import waits
from ostrel.timing import Moment
from ostrel.transport import (
    DEFAULT_CONNECT_TIMEOUT,
    DEFAULT_MAX_MESSAGE,
    ConnectFailed,
    Connection,
    Target,
    open_socket,
)

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable
    from pathlib import Path

    from ostrel.timing import Interval, Time

AUTHORITY_RELOAD_INTERVAL = 30.0
"""How often the file of a certificate authority is read again."""

_GENERATIONS = itertools.count()
_CERTIFICATE = b"-----BEGIN CERTIFICATE-----"


class AuthorityError(Exception):
    """A certificate authority cannot be used."""


class AuthorityUnreadableError(AuthorityError):
    def __init__(self, path: Path, error: OSError) -> None:
        super().__init__(
            f"cannot read the certificate authority in `{path}`: "
            f"{error.strerror or type(error).__name__}"
        )


class AuthorityUnusableError(AuthorityError):
    def __init__(self) -> None:
        super().__init__("it holds no certificate that can verify a gateway")


def authority_context(pem: bytes) -> ssl.SSLContext:
    """The context that verifies a gateway against the certificates in `pem` and no others."""
    if _CERTIFICATE not in pem:
        raise AuthorityUnusableError
    try:
        return ssl.create_default_context(cadata=pem.decode("ascii"))
    except (UnicodeDecodeError, ssl.SSLError, ValueError):
        raise AuthorityUnusableError from None


class Pool:
    """The shared connection of a client to one node address."""

    def __init__(
        self,
        target: Target,
        *,
        time: Time,
        connect_timeout: float = DEFAULT_CONNECT_TIMEOUT,
        max_message: int = DEFAULT_MAX_MESSAGE,
        opener: Callable[
            [Target], Awaitable[tuple[asyncio.StreamReader, asyncio.StreamWriter]]
        ] = open_socket,
    ) -> None:
        self._target = target
        self._time = time
        self._connect_timeout = connect_timeout
        self._max_message = max_message
        self._opener = opener
        self._held: tuple[int, Connection] | None = None
        self._retired: list[Connection] = []
        self._dialing = asyncio.Lock()
        self._ended = 0
        self._failed: ConnectFailed | None = None
        self._waiting = 0
        self._arrivals = asyncio.Event()
        self._closed = False

    @property
    def tls(self) -> ssl.SSLContext | None:
        """The context connections are verified against."""
        return self._target.tls

    def trust(self, context: ssl.SSLContext) -> None:
        """Verifies the connections made from now on against `context`; the one held stays."""
        self._target = replace(self._target, tls=context)

    async def connection(self) -> tuple[Connection, int]:
        """The shared connection and its generation, dialing when there is none that is usable."""
        self._refuse_when_closed()
        live = self._live()
        if live is not None:
            return live
        seen = self._ended
        self._waiting += 1
        self._arrivals.set()
        try:
            async with self._dialing:
                return await self._dialed(seen)
        finally:
            self._waiting -= 1

    async def fresh(self) -> Connection:
        """A connection of its own, which is never the shared one and which its taker closes."""
        self._refuse_when_closed()
        return await self._dial()

    async def until_waiting(self, count: int) -> None:
        """Returns once `count` requests wait for a connection."""
        while self._waiting < count:
            self._arrivals.clear()
            await self._arrivals.wait()

    async def abandon(self, generation: int | None) -> None:
        """Stops sharing the connection if it is `generation`, that no node answered on: the
        requests that start after this dial another, and the calls open on it go on over it."""
        if generation is not None and self._held is not None and self._held[0] == generation:
            gone = self._held[1]
            self._held = None
            self._retired = [*(held for held in self._retired if held.is_alive), gone]
            gone.retire()

    async def aclose(self) -> None:
        """Closes the shared connection and refuses the requests that come after."""
        self._closed = True
        if self._held is not None:
            await self._held[1].aclose()
        for gone in self._retired:
            await gone.aclose()

    def _refuse_when_closed(self) -> None:
        if self._closed:
            message = "the connection pool is closed"
            raise ConnectFailed(message)

    def _live(self) -> tuple[Connection, int] | None:
        if self._held is not None and self._held[1].is_usable:
            return self._held[1], self._held[0]
        return None

    async def _dialed(self, seen: int) -> tuple[Connection, int]:
        live = self._live()
        if live is not None:
            return live
        if self._ended > seen and self._failed is not None:
            raise self._failed
        try:
            connection = await self._dial()
        except ConnectFailed as failure:
            self._ended += 1
            self._failed = failure
            raise
        generation = next(_GENERATIONS)
        self._held = (generation, connection)
        self._ended += 1
        self._failed = None
        return connection, generation

    async def _dial(self) -> Connection:
        return await Connection.open(
            self._target,
            time=self._time,
            connect_timeout=self._connect_timeout,
            max_message=self._max_message,
            opener=self._opener,
        )


async def _read_file(path: Path) -> bytes:
    return await asyncio.to_thread(path.read_bytes)


class AuthorityReloader:
    """Reads a certificate authority file again every thirty seconds on the client's time.

    A changed authority is handed to `trust`, so the requests that start after the change verify
    with it; a file that cannot be read or used leaves the authority in use.
    """

    def __init__(
        self,
        path: Path,
        time: Time,
        trust: Callable[[ssl.SSLContext], None],
        read: Callable[[Path], Awaitable[bytes]],
        pem: bytes,
    ) -> None:
        self._path = path
        self._trust = trust
        self._read = read
        self._pem = pem
        interval = time.interval_at(
            waits.AUTHORITY_RELOAD,
            Moment(time.now() + AUTHORITY_RELOAD_INTERVAL),
            AUTHORITY_RELOAD_INTERVAL,
        )
        self._task = asyncio.create_task(self._reload_forever(interval))

    @classmethod
    async def start(
        cls,
        path: Path,
        time: Time,
        *,
        trust: Callable[[ssl.SSLContext], None],
        read: Callable[[Path], Awaitable[bytes]] = _read_file,
    ) -> AuthorityReloader:
        """Reads the authority, which must be usable, trusts it and starts reading it again."""
        try:
            pem = await read(path)
        except OSError as error:
            raise AuthorityUnreadableError(path, error) from error
        trust(authority_context(pem))
        return cls(path, time, trust, read, pem)

    async def aclose(self) -> None:
        """Stops reading the file."""
        self._task.cancel()
        await asyncio.wait({self._task})

    async def _reload_forever(self, interval: Interval) -> None:
        while True:
            await interval.tick()
            try:
                pem = await self._read(self._path)
                context = authority_context(pem)
            except (OSError, AuthorityUnusableError):
                continue
            if pem != self._pem:
                self._pem = pem
                self._trust(context)
