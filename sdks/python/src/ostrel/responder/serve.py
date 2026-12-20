"""`serve`: the builder of a responder, and the loop that keeps it connected."""

from __future__ import annotations

import asyncio
import logging
import weakref
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any

from ostrel import waits
from ostrel.gateway_rpcs import OpenedSession, RpcFailed
from ostrel.outcome import RpcCode
from ostrel.responder.ended import (
    EndedBroken,
    EndedDrained,
    EndedFailed,
    EndedGoAway,
    Rpc,
)
from ostrel.responder.ready import Ready
from ostrel.responder.registration import Draft, RegistrationError
from ostrel.responder.registrations import Registrations
from ostrel.responder.serve_error import ServeError
from ostrel.responder.session import Responder, Shutdown, never
from ostrel.timing import Elapsed, Moment

if TYPE_CHECKING:
    from collections.abc import Awaitable, Iterable

    from ostrel.bounds import Bounds
    from ostrel.gateway.v1 import gateway_pb2 as pb
    from ostrel.gateway_rpcs import Gateway
    from ostrel.responder.ended import Broken, Ended
    from ostrel.responder.handlers import Handlers
    from ostrel.responder.ready import ReadySender
    from ostrel.timing import Time

RENEWED_TOKEN_HELD = 60.0
"""How long a Session that opened with a renewed token must stay open for the node to be taken to
accept that token, in seconds: a Session that ends `UNAUTHENTICATED` sooner, after a renewal, ends
the responder."""

_LOG = logging.getLogger("ostrel.responder")


def with_responder_labels(
    responder: list[tuple[str, str]], own: list[tuple[str, str]]
) -> list[tuple[str, str]]:
    """The labels of one registration: those of the whole responder it does not name itself, then
    its own."""
    declared = {name for name, _value in own}
    return [*[(name, value) for name, value in responder if name not in declared], *own]


@dataclass
class _Declared:
    """One registration the program declared: the handlers it serves, and the settings that narrow
    it."""

    handlers: Handlers
    draft: Draft = field(default_factory=Draft)


class Serve:
    """A responder that is built and not yet running: the handlers it serves, and the settings that
    can only narrow what a node sends it. Nothing is checked until it runs, and nothing is sent
    before it is.

    A responder of several contracts declares one registration per contract with `and_serve`; they
    are carried by one Session. The settings each narrow the registration declared last.
    """

    def __init__(self, gateway: Gateway, handlers: Handlers) -> None:
        self._gateway = gateway
        self._declared = [_Declared(handlers)]
        self._responder_labels: list[tuple[str, str]] = []
        self._ready: ReadySender | None = None
        self._unrun: weakref.finalize[..., Serve] | None = None

    def and_serve(self, handlers: Handlers) -> Serve:
        """Declares one more registration, of the handlers of another contract, which the settings
        that follow narrow instead of the one before. It needs a group and a capacity of its own,
        and shares the one Session of the others."""
        self._declared.append(_Declared(handlers))
        return self

    def _draft(self) -> Draft:
        return self._declared[-1].draft

    def group(self, group: str) -> Serve:
        """The group the responder serves in."""
        self._draft().group = group
        return self

    def only(self, ops: Iterable[str]) -> Serve:
        """Serves only these ops of the handlers, instead of all of them."""
        self._draft().only = list(ops)
        return self

    def capacity(self, capacity: int) -> Serve:
        """How many invocations the responder takes on at once."""
        self._draft().capacity = capacity
        return self

    def drain_timeout(self, seconds: float) -> Serve:
        """How long a responder that shuts down waits for its handlers before it stops them."""
        self._draft().drain_timeout = seconds
        return self

    def label(self, name: str, value: str) -> Serve:
        """One label the registration declared last carries, such as its `zone`. It is in the
        `Register` of that registration alone."""
        self._draft().labels.append((name, value))
        return self

    def responder_label(self, name: str, value: str) -> Serve:
        """One label every registration of the responder carries: a registration that declares the
        same name itself keeps its own value."""
        self._responder_labels.append((name, value))
        return self

    def ready(self) -> Ready:
        """A signal that completes once the node accepted every registration of the responder,
        which a program awaits before it relies on being served. It is the signal of the responder
        that runs: asking again replaces the one given before, which then fails as a responder
        that never ran does."""
        if self._ready is not None:
            self._ready.send(ServeError.stopped_before_ready())
        if self._unrun is not None:
            self._unrun.detach()
        ready = Ready()
        self._ready = ready.sender()
        self._unrun = weakref.finalize(self, self._ready.send, ServeError.stopped_before_ready())
        return ready

    async def run(self) -> None:
        """Serves until a failure no other node would answer differently ends the responder."""
        await self.run_until(never())

    async def run_until(self, shutdown: Awaitable[None]) -> None:
        """Serves until `shutdown` completes, then drains: the responder takes no more invocations,
        waits up to its drain timeout for its handlers, gives up its registration and closes the
        session.

        A responder that lost its session keeps reconnecting, with the backoff of the sdk, and
        resumes where it was.
        """
        if self._unrun is not None:
            self._unrun.detach()
        ready, self._ready = self._ready, None
        signal = asyncio.ensure_future(shutdown)
        try:
            registrations = self._registrations()
        except ServeError as error:
            signal.cancel()
            if ready is not None:
                ready.send(error)
            raise
        gateway = self._gateway
        stop = Shutdown(signal, registrations.longest_drain_timeout(), gateway.time)
        responder = Responder(gateway, registrations, ready)
        try:
            await drive(gateway, responder, stop)
        except ServeError as error:
            responder.not_ready(error)
            raise
        finally:
            stop.cancel()
        responder.not_ready(None)

    def _registrations(self) -> Registrations:
        declared = []
        for each in self._declared:
            draft = Draft(
                group=each.draft.group,
                only=each.draft.only,
                capacity=each.draft.capacity,
                drain_timeout=each.draft.drain_timeout,
                labels=with_responder_labels(self._responder_labels, each.draft.labels),
            )
            declared.append((draft, each.handlers))
        try:
            return Registrations.of(declared)
        except RegistrationError as error:
            raise ServeError.registration(error) from error


def session_open_bound(unanswered: int, bounds: Bounds) -> float:
    """How long one attempt to open a session may take after `unanswered` attempts in a row that no
    node answered.

    A connection nobody answers never recovers by waiting, and a responder without a session
    serves nothing, so the first attempt is given up early; each one after it waits twice as long,
    up to the bound of an attempt on a call, so that a link that is only slow is eventually given
    the time it needs.
    """
    return min(bounds.session_open_start * 2 ** min(unanswered, 64), bounds.session_open_cap)


def drained_of_everything(shutdown: Shutdown, responder: Responder) -> bool:
    """Whether a responder that shut down has no attempt left to wait for, so that nothing is
    gained by waiting to reconnect."""
    return shutdown.requested_at is not None and not responder.has_attempts()


def transient(failed: RpcFailed) -> None:
    """Passes a session that could not be opened that is worth opening again, which only what no
    other attempt would change is not."""
    if failed.refusal is not None:
        code, message = failed.refusal
        if not code.is_transient:
            raise ServeError.refused(code, message)
        _LOG.info("the node refused the session %s: %s", code.debug_name, message)
    elif failed.token_error is not None:
        if not failed.token_error.is_transient():
            raise ServeError.no_token(failed.token_error)
        _LOG.info("the responder has no access token yet: %s", failed.token_error)
    elif failed.violation is not None:
        raise ServeError.refused(RpcCode.INTERNAL, str(failed.violation))
    elif failed.unwritten is not None:
        _LOG.info("no node received the opening of the session: %s", failed.unwritten)
    else:
        _LOG.info("no node answered the opening of the session within the bound of an attempt")


async def _opened(
    gateway: Gateway, hello: pb.SessionClientFrame, unanswered: int
) -> OpenedSession | RpcFailed | None:
    """The session, why it could not be opened, or none for a node that never answered."""
    try:
        await gateway.hold_token()
    except RpcFailed as failed:
        return failed
    bound = session_open_bound(unanswered, gateway.bounds)
    try:
        return await gateway.time.timeout(
            waits.SESSION_OPEN,
            bound,
            gateway.session(hello, bound),
        )
    except Elapsed:
        return None
    except RpcFailed as failed:
        return failed


async def _race_open(
    gateway: Gateway,
    shutdown: Shutdown,
    hello: pb.SessionClientFrame,
    unanswered: int,
    deadline: Moment | None,
) -> tuple[OpenedSession | RpcFailed | None] | None:
    """What opening the session came to, or none when a shutdown or the end of the time a
    responder that shut down waits came first."""
    time = gateway.time
    opening = asyncio.ensure_future(_opened(gateway, hello, unanswered))
    parts: list[asyncio.Future[Any]] = [
        opening,
        asyncio.ensure_future(shutdown.requested()),
    ]
    if deadline is not None:
        parts.append(asyncio.ensure_future(time.sleep_until(waits.RECONNECT_DEADLINE, deadline)))
    try:
        await asyncio.wait(parts, return_when=asyncio.FIRST_COMPLETED)
    finally:
        losers = [part for part in parts if not part.done()]
        for loser in losers:
            loser.cancel()
        await asyncio.gather(*losers, return_exceptions=True)
    if opening.done() and not opening.cancelled():
        return (opening.result(),)
    return None


class _Course:
    """What the loop that keeps a responder connected remembers between sessions."""

    def __init__(self) -> None:
        self.failures = 0
        self.unanswered = 0
        self.renewed = False


def _after_broken_session(
    gateway: Gateway, course: _Course, broken: Broken, *, held_for: float
) -> None:
    """What a session that broke asks of the loop: a renewed token for an unauthenticated end,
    and the end of the responder for one no other attempt would change."""
    if held_for >= RENEWED_TOKEN_HELD:
        course.renewed = False
    if not isinstance(broken, Rpc):
        return
    if broken.code is RpcCode.UNAUTHENTICATED:
        if course.renewed:
            raise ServeError.refused(broken.code, broken.message)
        course.renewed = True
        gateway.renew_token()
    elif not broken.code.is_transient:
        raise ServeError.refused(broken.code, broken.message)


async def _not_opened(
    gateway: Gateway, course: _Course, failed: RpcFailed | None, shutdown: Shutdown
) -> None:
    """Counts a session that could not be opened, which ends the responder only if no other
    attempt would change why, and waits before the next."""
    if failed is None:
        _LOG.info("no node answered the session; the responder opens it again on a new connection")
        course.unanswered += 1
    else:
        transient(failed)
        course.unanswered = 0
    course.failures += 1
    await backoff(gateway, course.failures, shutdown)


async def _after_session(  # noqa: PLR0913
    gateway: Gateway,
    responder: Responder,
    shutdown: Shutdown,
    course: _Course,
    ended: Ended,
    *,
    held_for: float,
) -> bool:
    """What a session that ended asks of the loop; whether the responder is done."""
    if isinstance(ended, EndedDrained):
        return True
    if isinstance(ended, EndedFailed):
        raise ended.error
    if isinstance(ended, EndedGoAway):
        course.failures = 0
        if not drained_of_everything(shutdown, responder):
            await pause(gateway.time, ended.wait, shutdown)
        return False
    assert isinstance(ended, EndedBroken)  # noqa: S101
    if responder.was_registered():
        course.failures = 0
    _LOG.info("the responder reconnects: %s", ended.broken)
    _after_broken_session(gateway, course, ended.broken, held_for=held_for)
    if not drained_of_everything(shutdown, responder):
        course.failures += 1
        await backoff(gateway, course.failures, shutdown)
    return False


async def drive(gateway: Gateway, responder: Responder, shutdown: Shutdown) -> None:
    course = _Course()
    time = gateway.time
    while True:
        deadline = shutdown.deadline()
        if deadline is not None and (not responder.has_attempts() or time.now() >= deadline):
            return
        opening = responder.opening()
        raced = await _race_open(gateway, shutdown, opening.hello, course.unanswered, deadline)
        if raced is None:
            continue
        (opened,) = raced
        if not isinstance(opened, OpenedSession):
            await _not_opened(gateway, course, opened, shutdown)
            continue
        course.unanswered = 0
        session_opened = time.now()
        ended = await responder.serve_session(
            opened.stream, resuming=opening.resuming, shutdown=shutdown
        )
        if await _after_session(
            gateway, responder, shutdown, course, ended, held_for=time.now() - session_opened
        ):
            return


async def backoff(gateway: Gateway, failures: int, shutdown: Shutdown) -> None:
    """Waits the window the backoff draws for one more consecutive failure."""
    await pause(gateway.time, gateway.backoff.after(failures), shutdown)


async def pause(time: Time, wait: float, shutdown: Shutdown) -> None:
    """Waits, until a shutdown is requested if that comes first, and never past the moment a
    responder that shut down stops waiting for its handlers."""
    until = Moment(time.now() + wait)
    deadline = shutdown.deadline()
    if deadline is not None:
        until = min(until, deadline)
    parts: list[asyncio.Future[None]] = [
        asyncio.ensure_future(time.sleep_until(waits.RECONNECT_BACKOFF, until)),
        asyncio.ensure_future(shutdown.requested()),
    ]
    try:
        await asyncio.wait(parts, return_when=asyncio.FIRST_COMPLETED)
    finally:
        losers = [part for part in parts if not part.done()]
        for loser in losers:
            loser.cancel()
        await asyncio.gather(*losers, return_exceptions=True)
