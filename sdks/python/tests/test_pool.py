"""The connection a client's requests share: made when first needed, again after it is lost."""

from __future__ import annotations

import asyncio
import ssl
from typing import TYPE_CHECKING

import pytest

from ostrel import waits
from ostrel.pool import (
    AuthorityReloader,
    AuthorityUnreadableError,
    AuthorityUnusableError,
    Pool,
    authority_context,
)
from ostrel.timing import Time
from ostrel.transport import ConnectFailed, Target
from support.aio import async_test, bounded
from support.manual_time import ManualTime
from support.peer import ScriptedPeer
from support.tls import contexts

if TYPE_CHECKING:
    from pathlib import Path


class Dials:
    """An opener that counts its dials, records what each asked for, and can hold or fail them."""

    def __init__(self, peer: ScriptedPeer) -> None:
        self.peer = peer
        self.targets: list[Target] = []
        self.gate: asyncio.Event | None = None
        self.failure: OSError | None = None
        self._started = asyncio.Event()

    async def __call__(self, target: Target) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
        self.targets.append(target)
        self._started.set()
        if self.gate is not None:
            await self.gate.wait()
        if self.failure is not None:
            raise self.failure
        return await asyncio.open_connection(self.peer.listening.host, self.peer.listening.port)

    async def until_started(self) -> None:
        await bounded("a dial to start", self._started.wait())


def pool_of(peer: ScriptedPeer, dials: Dials, clock: ManualTime | None = None) -> Pool:
    target = Target(peer.listening.host, peer.listening.port)
    return Pool(target, time=Time(clock or ManualTime()), opener=dials)


@async_test
async def test_the_first_request_dials_and_the_ones_after_it_share_the_connection() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        first, first_generation = await bounded("the first", pool.connection())
        second, second_generation = await bounded("the second", pool.connection())
        assert first is second
        assert first_generation == second_generation
        assert len(dials.targets) == 1
        await pool.aclose()


@async_test
async def test_a_connection_lost_is_replaced_by_one_of_another_generation() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        first, first_generation = await bounded("the first", pool.connection())
        (await peer.connection()).close()
        await first.until_lost()
        second, second_generation = await bounded("the second", pool.connection())
        assert second is not first
        assert second_generation != first_generation
        assert len(dials.targets) == 2
        await pool.aclose()


@async_test
async def test_a_connection_going_away_serves_what_it_has_and_a_new_request_dials_another() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        first, _generation = await bounded("the first", pool.connection())
        node = await peer.connection()
        stream = await first.open_stream("/p")
        await stream.write(b"request", last=True)
        seen = await node.request()
        node.goaway(last_stream_id=1)
        seen.send(b"still answered")
        assert await stream.read() == b"still answered"
        second, _next = await bounded("the second", pool.connection())
        assert second is not first
        seen.finish(0)
        assert await stream.read() is None
        await pool.aclose()


@async_test
async def test_requests_that_start_together_wait_for_one_dial() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        dials.gate = asyncio.Event()
        pool = pool_of(peer, dials)
        waiting = [asyncio.ensure_future(pool.connection()) for _ in range(3)]
        await dials.until_started()
        await pool.until_waiting(3)
        assert len(dials.targets) == 1
        dials.gate.set()
        results = [await bounded("a connection", task) for task in waiting]
        assert {id(connection) for connection, _generation in results} == {id(results[0][0])}
        assert len(dials.targets) == 1
        await pool.aclose()


@async_test
async def test_requests_that_waited_for_a_dial_that_failed_all_take_its_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        dials.gate = asyncio.Event()
        dials.failure = ConnectionRefusedError("nobody home")
        pool = pool_of(peer, dials)
        waiting = [asyncio.ensure_future(pool.connection()) for _ in range(3)]
        await dials.until_started()
        await pool.until_waiting(3)
        dials.gate.set()
        for task in waiting:
            with pytest.raises(ConnectFailed, match="nobody home"):
                await bounded("a failure", task)
        assert len(dials.targets) == 1
        dials.failure = None
        await bounded("a later connection", pool.connection())
        assert len(dials.targets) == 2
        await pool.aclose()


@async_test
async def test_a_connection_of_its_own_is_never_the_shared_one() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        shared, _generation = await bounded("the shared", pool.connection())
        own = await bounded("its own", pool.fresh())
        assert own is not shared
        assert len(dials.targets) == 2
        again, _same = await bounded("the shared again", pool.connection())
        assert again is shared
        await own.aclose()
        await pool.aclose()


@async_test
async def test_a_connection_of_its_own_that_cannot_be_made_is_a_request_never_written() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        dials.failure = ConnectionRefusedError("nobody home")
        with pytest.raises(ConnectFailed):
            await bounded("the failure", pool_of(peer, dials).fresh())


@async_test
async def test_a_connection_made_after_a_new_authority_is_trusted_verifies_with_it(
    tmp_path: Path,
) -> None:
    _server, first_context = contexts(tmp_path)
    (tmp_path / "other").mkdir()
    _other_server, second_context = contexts(tmp_path / "other")
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        target = Target(peer.listening.host, peer.listening.port, tls=first_context)
        pool = Pool(target, time=Time(ManualTime()), opener=dials)
        first, _generation = await bounded("the first", pool.connection())
        pool.trust(second_context)
        assert await bounded("the same", pool.connection()) == (first, _generation)
        (await peer.connection()).close()
        await first.until_lost()
        await bounded("the next", pool.connection())
        assert [made.tls for made in dials.targets] == [first_context, second_context]
        await pool.aclose()


@async_test
async def test_closing_a_pool_closes_its_connection_and_refuses_the_requests_after_it() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        connection, _generation = await bounded("the connection", pool.connection())
        await pool.aclose()
        await connection.until_lost()
        with pytest.raises(ConnectFailed, match="closed"):
            await pool.connection()


def test_an_authority_is_a_context_that_trusts_the_certificates_it_holds(tmp_path: Path) -> None:
    server, _client = contexts(tmp_path)
    assert isinstance(authority_context((tmp_path / "node.pem").read_bytes()), ssl.SSLContext)
    assert server is not None


@pytest.mark.parametrize(
    "pem",
    [
        b"",
        b"not a certificate",
        b"\xff\xfe",
        b"-----BEGIN CERTIFICATE-----\nbm90\n-----END CERTIFICATE-----\n",
        b"-----BEGIN CERTIFICATE-----\n\xff\n-----END CERTIFICATE-----\n",
    ],
)
def test_an_authority_that_holds_no_certificate_is_unusable(pem: bytes) -> None:
    with pytest.raises(AuthorityUnusableError):
        authority_context(pem)


class Authority:
    """A certificate authority file a test changes by hand, and the pool it is trusted by."""

    def __init__(self, tmp_path: Path) -> None:
        self.path = tmp_path / "ca.pem"
        self.contents: bytes | OSError = b""
        self.trusted: list[ssl.SSLContext] = []

    async def read(self, path: Path) -> bytes:
        assert path == self.path
        if isinstance(self.contents, OSError):
            raise self.contents
        return self.contents

    def trust(self, context: ssl.SSLContext) -> None:
        self.trusted.append(context)


def pem_of(directory: Path) -> bytes:
    directory.mkdir(exist_ok=True)
    contexts(directory)
    return (directory / "node.pem").read_bytes()


@async_test
async def test_an_authority_that_cannot_be_used_when_the_client_starts_is_refused(
    tmp_path: Path,
) -> None:
    authority = Authority(tmp_path)
    authority.contents = b"nothing"
    clock = ManualTime()
    with pytest.raises(AuthorityUnusableError):
        await AuthorityReloader.start(
            authority.path, Time(clock), trust=authority.trust, read=authority.read
        )
    authority.contents = FileNotFoundError(2, "No such file or directory")
    with pytest.raises(AuthorityUnreadableError, match="No such file"):
        await AuthorityReloader.start(
            authority.path, Time(clock), trust=authority.trust, read=authority.read
        )
    assert authority.trusted == []


@async_test
async def test_the_authority_is_read_again_every_thirty_seconds_and_a_changed_one_is_trusted(
    tmp_path: Path,
) -> None:
    authority = Authority(tmp_path)
    first, second = pem_of(tmp_path / "a"), pem_of(tmp_path / "b")
    authority.contents = first
    clock = ManualTime()
    reloader = await AuthorityReloader.start(
        authority.path, Time(clock), trust=authority.trust, read=authority.read
    )
    assert len(authority.trusted) == 1
    await clock.until_asleep(waits.AUTHORITY_RELOAD)
    clock.advance(29.5)
    assert clock.asleep(waits.AUTHORITY_RELOAD) == 1
    clock.advance(0.5)
    assert clock.asleep(waits.AUTHORITY_RELOAD) == 0
    await clock.until_asleep(waits.AUTHORITY_RELOAD)
    assert len(authority.trusted) == 1
    authority.contents = second
    clock.advance(30.0)
    await clock.until_asleep(waits.AUTHORITY_RELOAD)
    assert len(authority.trusted) == 2
    await reloader.aclose()


@async_test
async def test_an_authority_that_cannot_be_used_after_a_change_leaves_the_one_in_use(
    tmp_path: Path,
) -> None:
    authority = Authority(tmp_path)
    good = pem_of(tmp_path / "a")
    authority.contents = good
    clock = ManualTime()
    reloader = await AuthorityReloader.start(
        authority.path, Time(clock), trust=authority.trust, read=authority.read
    )
    for bad in (b"garbage", PermissionError(13, "Permission denied")):
        await clock.until_asleep(waits.AUTHORITY_RELOAD)
        authority.contents = bad
        clock.advance(30.0)
    await clock.until_asleep(waits.AUTHORITY_RELOAD)
    assert len(authority.trusted) == 1
    authority.contents = good
    clock.advance(30.0)
    await clock.until_asleep(waits.AUTHORITY_RELOAD)
    assert len(authority.trusted) == 1
    await reloader.aclose()


@async_test
async def test_closing_a_reloader_ends_its_wait(tmp_path: Path) -> None:
    clock = ManualTime()
    authority = Authority(tmp_path)
    authority.contents = pem_of(tmp_path / "a")
    reloader = await AuthorityReloader.start(
        authority.path, Time(clock), trust=authority.trust, read=authority.read
    )
    await clock.until_asleep(waits.AUTHORITY_RELOAD)
    await reloader.aclose()
    assert clock.asleep(waits.AUTHORITY_RELOAD) == 0


@async_test
async def test_a_pool_that_never_dialed_closes_and_refuses_what_comes_after() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        await pool.aclose()
        with pytest.raises(ConnectFailed, match="closed"):
            await pool.fresh()
        assert dials.targets == []


@async_test
async def test_a_wait_for_requests_that_are_not_there_yet_returns_when_they_arrive() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        dials.gate = asyncio.Event()
        pool = pool_of(peer, dials)
        counting = asyncio.ensure_future(pool.until_waiting(2))
        assert not counting.done()
        first = asyncio.ensure_future(pool.connection())
        second = asyncio.ensure_future(pool.connection())
        await bounded("two requests to wait", counting)
        dials.gate.set()
        await bounded("the first", first)
        await bounded("the second", second)
        await pool.aclose()


@async_test
async def test_the_authority_file_of_the_filesystem_is_read_by_default(tmp_path: Path) -> None:
    (tmp_path / "ca.pem").write_bytes(pem_of(tmp_path / "a"))
    clock = ManualTime()
    trusted: list[ssl.SSLContext] = []
    reloader = await AuthorityReloader.start(tmp_path / "ca.pem", Time(clock), trust=trusted.append)
    assert len(trusted) == 1
    await reloader.aclose()


@async_test
async def test_a_connection_given_up_is_closed_and_the_next_request_dials_another() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        first, generation = await bounded("the first", pool.connection())
        await pool.abandon(generation)
        await first.until_lost()
        second, other = await bounded("the second", pool.connection())
        assert second is not first
        assert other != generation
        assert len(dials.targets) == 2
        await pool.aclose()


@async_test
async def test_a_connection_given_up_serves_the_calls_open_on_it_then_closes() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        first, generation = await bounded("the first", pool.connection())
        node = await peer.connection()
        stream = await first.open_stream("/p")
        await stream.write(b"request", last=True)
        seen = await node.request()

        await pool.abandon(generation)
        second, other = await bounded("the second", pool.connection())
        seen.send(b"still answered")

        assert (second is not first, other != generation) == (True, True)
        assert await stream.read() == b"still answered"
        seen.finish(0)
        assert await stream.read() is None
        await first.until_lost()
        await pool.aclose()


@async_test
async def test_giving_up_a_connection_no_longer_shared_leaves_the_shared_one() -> None:
    async with ScriptedPeer.listen() as peer:
        dials = Dials(peer)
        pool = pool_of(peer, dials)
        first, generation = await bounded("the first", pool.connection())
        (await peer.connection()).close()
        await first.until_lost()
        second, _other = await bounded("the second", pool.connection())
        await pool.abandon(generation)
        await pool.abandon(None)
        assert second.is_usable
        again, _same = await bounded("the shared one", pool.connection())
        assert again is second
        await pool.aclose()


@async_test
async def test_giving_up_before_any_connection_was_made_is_no_error() -> None:
    async with ScriptedPeer.listen() as peer:
        pool = pool_of(peer, Dials(peer))
        await pool.abandon(0)
        await pool.aclose()


@async_test
async def test_a_connection_retired_takes_no_new_call() -> None:
    async with ScriptedPeer.listen() as peer:
        pool = pool_of(peer, Dials(peer))
        first, _generation = await bounded("the first", pool.connection())
        before = first.is_usable

        first.retire()

        assert (before, first.is_usable) == (True, False)
        await pool.aclose()
