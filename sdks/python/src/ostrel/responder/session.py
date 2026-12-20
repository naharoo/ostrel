"""One Session of a responder, from its `Hello` to the moment it ends, and what the responder keeps
from one Session to the next: its registration, its credits and the attempts it is running."""

from __future__ import annotations

import asyncio
import logging
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

from ostrel import waits
from ostrel.outcome import RpcCode
from ostrel.responder import frames
from ostrel.responder.attempts import Ack, Acknowledged, Attempts, AttemptsError
from ostrel.responder.cancelled import Requested, StreamEnded
from ostrel.responder.ended import (
    Closed,
    EndedBroken,
    EndedDrained,
    EndedFailed,
    EndedGoAway,
    EndSession,
    RegistrationLost,
    Rpc,
    Silent,
    Stalled,
)
from ostrel.responder.link import Link
from ostrel.responder.registrations import ChargeError, ChargeFault
from ostrel.responder.reported import Failed
from ostrel.responder.serve_error import ServeError
from ostrel.responder.stream import OutboundItem
from ostrel.responder.violation import SessionViolation, SessionViolationKind
from ostrel.timing import Elapsed, Moment
from ostrel.token import TokenError

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from ostrel.gateway.v1 import gateway_pb2 as pb
    from ostrel.gateway_rpcs import Gateway
    from ostrel.responder.ended import Broken, Ended
    from ostrel.responder.ids import AttemptRef
    from ostrel.responder.ready import ReadySender
    from ostrel.responder.registrations import Registrations
    from ostrel.timing import Time
    from ostrel.token import AccessToken
    from ostrel.transport import CallStream

PROGRESS = "progress"
"""The capability a node lists when it takes the progress a handler reports."""

DRAIN_ACK = "drain_ack"
"""The capability a node lists when it answers a `Drain` with `Drained`."""

RESUME = "resume"
"""The capability a node lists when it re-binds a reconnecting responder's registrations."""

SETTLE = 2.0
"""How long a responder that finished draining waits for the node to end the stream it wrote its
last frames to, in seconds."""

_LOG = logging.getLogger("ostrel.responder")


async def _never() -> None:
    await asyncio.get_running_loop().create_future()


class Shutdown:
    """A requested shutdown of the responder, which completes once."""

    def __init__(self, signal: asyncio.Future[None], drain_timeout: float, time: Time) -> None:
        self._signal: asyncio.Future[None] | None = signal
        self.requested_at: Moment | None = None
        """When the shutdown was requested, which each registration's drain timeout counts from."""
        self._drain_timeout = drain_timeout
        self._time = time

    def deadline(self) -> Moment | None:
        """When the responder stops waiting for its handlers, once a shutdown was requested: the
        drain timeout of the registration that waits longest."""
        if self.requested_at is None:
            return None
        return Moment(self.requested_at + self._drain_timeout)

    async def requested(self) -> None:
        """Completes when the shutdown is requested, and never again after that."""
        signal = self._signal
        if signal is None:
            await _never()
            return
        await asyncio.shield(signal)
        if self._signal is not None:
            self._signal = None
            self.requested_at = self._time.now()

    def cancel(self) -> None:
        """The responder ended before a shutdown was requested."""
        if self._signal is not None:
            self._signal.cancel()


def violated(violation: SessionViolation) -> EndSession:
    return EndSession(EndedFailed(ServeError.violated(violation)))


@dataclass(frozen=True)
class Opening:
    """What a Session is opened with: the `Hello`, and whether it asks the node to resume the last
    Session."""

    hello: pb.SessionClientFrame
    resuming: bool


@dataclass
class _PreviousSession:
    id: str
    resumable: bool


@dataclass
class _Draining:
    """Where a drain stands: each registration waits for its own handlers until its own deadline."""

    pending: list[tuple[int, Moment]]
    expired: list[int]
    drained: bool = False
    """Whether the node said it claims nothing more for the Session and has sent what it had
    claimed."""

    def next_due(self) -> Moment | None:
        return min((due for _index, due in self.pending), default=None)

    def expire(self, now: Moment) -> None:
        """Moves every registration whose deadline has come to the expired ones."""
        later = [(index, due) for index, due in self.pending if due > now]
        self.expired.extend(index for index, due in self.pending if due <= now)
        self.pending = later


@dataclass
class _Live:
    """What one open Session knows that the responder does not keep."""

    link: Link
    welcomed: frames.Welcome
    last_heard: Moment
    draining: _Draining | None = None

    def takes_progress(self) -> bool:
        return self.welcomed.lists(PROGRESS)

    def node_done_sending(self) -> bool:
        """Whether the node is done sending invocations to a draining Session: it said so, or it
        is a node that never says so and the responder waits for its handlers alone."""
        return self.draining is not None and (
            self.draining.drained or not self.welcomed.lists(DRAIN_ACK)
        )


def told_by_the_node(stream: CallStream) -> Broken:
    """Why a Session whose stream closed ended. A write finds the stream closed when the node ended
    the Session and the transport dropped what the responder writes; the status the node ended it
    with is then already on the stream. Only a stream that ended with no status is a closed one."""
    status = stream.status
    if status is None:
        return Closed()
    return Rpc(RpcCode.from_wire(status.code), status.message)


async def next_frame(stream: CallStream) -> pb.SessionServerFrame:
    from ostrel.gateway.v1 import gateway_pb2 as wire  # noqa: PLC0415

    message = await stream.read()
    if message is None:
        raise EndSession(EndedBroken(told_by_the_node(stream)))
    return wire.SessionServerFrame.FromString(message)


class Responder:
    """The responder: what outlives any one Session."""

    def __init__(
        self, gateway: Gateway, registrations: Registrations, ready: ReadySender | None
    ) -> None:
        self.gateway = gateway
        self.registrations = registrations
        self.attempts = Attempts(gateway.time)
        self._previous: _PreviousSession | None = None
        self._registered_in_last_session = False
        self._ready = ready

    def not_ready(self, error: ServeError | None) -> None:
        """The responder ended, which a program still waiting for it to be registered is told,
        with the reason."""
        if self._ready is not None:
            ready, self._ready = self._ready, None
            ready.send(error if error is not None else ServeError.stopped_before_ready())

    def has_attempts(self) -> bool:
        return not self.attempts.is_empty()

    def was_registered(self) -> bool:
        """Whether the last Session got as far as holding every registration, which is what a
        failure to open the next one is counted from."""
        return self._registered_in_last_session

    def opening(self) -> Opening:
        """What the next Session is opened with."""
        resume = self._resume()
        return Opening(frames.hello(resume), resume is not None)

    def _resume(self) -> pb.Resume | None:
        previous = self._previous
        if previous is None or not previous.resumable:
            return None
        registrations = self.registrations.resumed()
        if not registrations:
            return None
        return frames.resume(previous.id, registrations, self.attempts.in_flight())

    async def serve_session(
        self, stream: CallStream, *, resuming: bool, shutdown: Shutdown
    ) -> Ended:
        """Carries one Session until it ends, and says how."""
        self._registered_in_last_session = False
        link = Link(stream)
        try:
            await self._carry(link, stream, resuming=resuming, shutdown=shutdown)
        except EndSession as ended:
            result = ended.ended
        self.attempts.abort_streams()
        await self._end_link(link, result, stream)
        if isinstance(result, EndedBroken) and isinstance(result.broken, Closed):
            return EndedBroken(told_by_the_node(stream))
        return result

    async def _end_link(self, link: Link, ended: Ended, stream: CallStream) -> None:
        """Closes what the responder writes. A responder that finished draining waits for the node
        to end its side, so that the last frames it wrote, the results of the handlers it stopped
        and the deregistrations, are on the wire when it returns: a stream dropped at once is
        cancelled with whatever it still holds."""
        broken = isinstance(ended, EndedBroken) and isinstance(ended.broken, Closed | Stalled)
        if broken:
            await link.abort()
            return
        time = self.gateway.time
        try:
            await time.timeout(waits.SESSION_SETTLE, SETTLE, link.close())
        except Elapsed:
            await link.abort()
            return
        if isinstance(ended, EndedDrained):
            await self._settle(stream)

    async def _settle(self, stream: CallStream) -> None:
        async def until_ended() -> None:
            while stream.status is None:
                try:
                    if await stream.read() is None:
                        return
                except Exception:
                    return

        try:
            await self.gateway.time.timeout(waits.SESSION_SETTLE, SETTLE, until_ended())
        except Elapsed:
            stream.cancel()

    async def _carry(
        self, link: Link, stream: CallStream, *, resuming: bool, shutdown: Shutdown
    ) -> None:
        try:
            welcomed = frames.first_welcome(await next_frame(stream))
        except SessionViolation as violation:
            raise violated(violation) from None
        self._begin(welcomed, link, resuming=resuming)
        live = _Live(link, welcomed, self.gateway.time.now())
        await self._exchange(live, stream, shutdown, resuming=resuming)

    def _begin(self, welcomed: frames.Welcome, link: Link, *, resuming: bool) -> None:
        """What a welcomed Session starts with: the node's view of the attempts, no credits, and a
        registration for each one the node does not re-bind."""
        if welcomed.deprecated:
            _LOG.warning("the node serves this sdk release only as deprecated")
        self._previous = _PreviousSession(welcomed.session_id, welcomed.lists(RESUME))
        self.registrations.new_session()
        for attempt in welcomed.gone:
            self.attempts.gone(attempt)
        if resuming and welcomed.lists(RESUME):
            registers = self.registrations.unbound_registers()
        else:
            registers = self.registrations.fresh_registers()
        for register in registers:
            link.send(frames.register(register))

    async def _exchange(
        self, live: _Live, stream: CallStream, shutdown: Shutdown, *, resuming: bool
    ) -> None:
        interval = live.welcomed.heartbeat_interval
        self.attempts.resend_within(interval)
        time = self.gateway.time
        beat = time.interval_at(waits.SESSION_HEARTBEAT, Moment(time.now() + interval), interval)
        # The node publishes a stop only to the Sessions it has open, so what stopped while this
        # responder had none is told by the first heartbeat, which cannot wait an interval. It
        # waits for the node to confirm the registrations and for their credits to be granted,
        # because a heartbeat advertises the credits the responder holds, and one written before
        # them leaves the responder advertising none until the next.
        first_beat_owed = resuming
        authenticated_with = await self._token_or_none()
        waiting = _Waiting()
        try:
            while True:
                self._begin_drain(live, shutdown)
                self.attempts.retry_due(time.now())
                self._flush(live)
                if first_beat_owed and self.registrations.all_confirmed():
                    first_beat_owed = False
                    self._beat(live)
                    beat.reset()
                    waiting.forget("tick")
                if live.node_done_sending() and self.attempts.is_empty():
                    raise EndSession(self._finish(live, written=True))
                waiting.arm("frame", lambda: next_frame(stream))
                waiting.arm("finished", self.attempts.finish_next)
                waiting.arm("tick", beat.tick)
                waiting.arm("wake", self.attempts.progress_wake().wait)
                if live.draining is None:
                    waiting.arm("shutdown", shutdown.requested)
                waiting.arm_timers(self._timers(live, time))
                await waiting.until_something_happens()
                authenticated_with = await self._something_happened(
                    waiting, live, authenticated_with
                )
        finally:
            await waiting.cancel_all()

    def _timers(self, live: _Live, time: Time) -> dict[str, Awaitable[None]]:
        """The waits that end for a moment and not for an event, each for as long as it matters."""
        timers: dict[str, Awaitable[None]] = {}
        confirmed = self.registrations.all_confirmed()
        progress_due = self.attempts.next_progress_due(time.now()) if confirmed else None
        if progress_due is not None:
            timers["progress"] = time.sleep_until(waits.SESSION_PROGRESS, progress_due)
        retry_due = self.attempts.next_retry_due()
        if retry_due is not None:
            timers["retry"] = time.sleep_until(waits.SESSION_RESULT_RETRY, retry_due)
        drain_due = live.draining.next_due() if live.draining is not None else None
        if drain_due is not None:
            timers["drain"] = time.sleep_until(waits.SESSION_DRAIN, drain_due)
        if confirmed and self.attempts.has_stream_backlog():
            timers["room"] = live.link.more_room()
        return timers

    async def _something_happened(
        self, waiting: _Waiting, live: _Live, authenticated_with: AccessToken | None
    ) -> AccessToken | None:
        time = self.gateway.time
        frame = waiting.taken("frame")
        if frame is not None:
            live.last_heard = time.now()
            try:
                served = frames.served_of(frame.result())
            except SessionViolation as violation:
                raise violated(violation) from None
            self._handle(served, live)
        waiting.taken("finished")
        tick = waiting.taken("tick")
        if tick is not None:
            tick.result()
            self._beat(live)
            waiting.arm("renewal", self.gateway.current_token)
        renewal = waiting.taken("renewal")
        if renewal is not None:
            authenticated_with = self._reauthenticate(renewal, live, authenticated_with)
        waiting.taken("wake")
        waiting.taken("shutdown")
        if waiting.timer_ended("drain"):
            ended = self._drain_expired(live)
            if ended is not None:
                raise EndSession(ended)
        return authenticated_with

    async def _token_or_none(self) -> AccessToken | None:
        try:
            return await self.gateway.current_token()
        except TokenError:
            return None

    def _begin_drain(self, live: _Live, shutdown: Shutdown) -> None:
        if live.draining is not None or shutdown.requested_at is None:
            return
        live.link.send(frames.drain())
        deadlines = self.registrations.drain_deadlines(shutdown.requested_at)
        live.draining = _Draining([(index, Moment(due)) for index, due in deadlines], [])

    def _drain_expired(self, live: _Live) -> Ended | None:
        """The registrations whose drain timeout came have their handlers stopped. The Session
        ends once no attempt is left that a registration still waiting for its handlers owns and
        the node is done sending invocations, or when the longest drain timeout comes, whatever
        the node said."""
        draining = live.draining
        if draining is None:
            return None
        draining.expire(self.gateway.time.now())
        everyone_expired = not draining.pending
        expired = list(draining.expired)
        self.attempts.stop_for_drain(
            lambda attempt: everyone_expired or self.registrations.owned_by(expired, attempt)
        )
        written = True
        try:
            self._flush(live)
        except EndSession as failed:
            written = False
            failure = failed.ended
        waiting = any(
            not self.registrations.owned_by(expired, attempt)
            for attempt in self.attempts.in_flight()
        )
        if everyone_expired or (not waiting and live.node_done_sending()):
            return self._finish(live, written=written, failure=None if written else failure)
        return None

    def _flush(self, live: _Live) -> None:
        """Writes what is due: results, then the credits each registration's capacity leaves free,
        then progress. Nothing is written until the node holds every registration."""
        if not self.registrations.all_confirmed():
            return
        for attempt, frame in self.attempts.take_stream_frames(live.link.room_for_streams()):
            if isinstance(frame, OutboundItem):
                live.link.send(frames.stream_item(attempt, frame.seq, frame.payload))
            else:
                live.link.send(frames.stream_credits(attempt, frame.items, frame.bytes))
        for attempt, reported in self.attempts.due_results():
            live.link.send(frames.result(attempt, reported))
        if live.draining is None:
            for reg_id, free in self.registrations.grants(self.attempts.in_flight()):
                live.link.send(frames.grant(reg_id, free))
        for attempt, progress in self.attempts.due_progress(self.gateway.time.now()):
            if live.takes_progress():
                live.link.send(
                    frames.progress_heartbeat(attempt, progress.percent, progress.message)
                )

    def _finish(self, live: _Live, *, written: bool, failure: Ended | None = None) -> Ended:
        """The end of a drain: every registration is given up and the Session closed, unless
        writing failed."""
        if not written:
            return failure if failure is not None else EndedDrained()
        try:
            for reg_id in self.registrations.reg_ids():
                live.link.send(frames.deregister(reg_id))
        except EndSession as failed:
            return failed.ended
        return EndedDrained()

    def _beat(self, live: _Live) -> None:
        silent = self.gateway.time.now() - live.last_heard
        if silent >= live.welcomed.lease_ttl:
            raise EndSession(EndedBroken(Silent(silent)))
        live.link.send(frames.heartbeat(self.attempts.in_flight()))

    @staticmethod
    def _reauthenticate(
        token: asyncio.Future[AccessToken], live: _Live, authenticated_with: AccessToken | None
    ) -> AccessToken | None:
        """Tells the node of a token the client renewed since the Session was authenticated."""
        try:
            renewed = token.result()
        except TokenError as error:
            _LOG.warning("the session could not be re-authenticated: %s", error)
            return authenticated_with
        if renewed != authenticated_with:
            live.link.send(frames.reauth(renewed.expose()))
            return renewed
        return authenticated_with

    def _handle(self, served: frames.Served, live: _Live) -> None:
        if isinstance(served, frames.Welcome):
            raise violated(SessionViolation(SessionViolationKind.WELCOME_TWICE))
        if isinstance(served, frames.Registered):
            self._registered(served.reg_ref, served.reg_id)
        elif isinstance(served, frames.RegisterFailed):
            raise EndSession(self._refused(live, served))
        elif isinstance(served, frames.Invoked):
            self._invoked(served)
        elif isinstance(served, frames.UnreadableInvocation):
            self._unreadable(served)
        elif isinstance(served, frames.HeartbeatAck):
            self._acked(served)
        elif isinstance(served, frames.ResultAck):
            self._result_acknowledged(served)
        else:
            self._handle_traffic(served, live)

    def _handle_traffic(self, served: frames.Served, live: _Live) -> None:
        if isinstance(served, frames.Cancel):
            self.attempts.stop(served.attempt, Requested(served.reason))
        elif isinstance(served, frames.ReAuthed):
            _LOG.debug("the node renewed the session's authentication")
        elif isinstance(served, frames.GoAway):
            raise EndSession(EndedGoAway(served.reconnect_after or 0.0))
        elif isinstance(served, frames.StreamItem):
            self.attempts.stream_item(served.attempt, served.seq, served.payload)
        elif isinstance(served, frames.StreamCredits):
            self.attempts.stream_credits(served.attempt, served.items, served.size)
        elif isinstance(served, frames.StreamHalfClose):
            self.attempts.stream_half_close(served.attempt, served.seq)
        elif isinstance(served, frames.StreamEnd):
            self.attempts.stop(served.attempt, StreamEnded(served.code, served.detail_code))
        else:
            self._drained(live)

    @staticmethod
    def _drained(live: _Live) -> None:
        if live.draining is None:
            raise violated(SessionViolation.drained_unasked())
        live.draining.drained = True

    def _result_acknowledged(self, served: frames.ResultAck) -> None:
        answer = self.attempts.acknowledged(
            served.attempt, Ack(accepted=served.accepted, retry=served.retry)
        )
        if answer is Acknowledged.REFUSED:
            _LOG.info(
                "the node refused the result of an attempt for good (call %s)",
                served.attempt.call_id,
            )
        elif answer is Acknowledged.UNKNOWN:
            _LOG.debug(
                "the node answered a result this responder holds none of (call %s)",
                served.attempt.call_id,
            )

    def _registered(self, reg_ref: str, reg_id: str) -> None:
        """The node holds a registration: once it holds every one the responder is ready."""
        held_every_registration = self.registrations.all_confirmed()
        index = self.registrations.confirm(reg_ref, reg_id)
        if index is None:
            _LOG.debug("the node registered `%s`, which this responder never asked for", reg_ref)
            return
        _LOG.info(
            "the responder is registered (group %s, registration %s)",
            self.registrations.group(index),
            reg_id,
        )
        if not held_every_registration and self.registrations.all_confirmed():
            self._registered_in_last_session = True
            self.attempts.resend_all()
            if self._ready is not None:
                ready, self._ready = self._ready, None
                ready.send(None)

    def _refused(self, live: _Live, refused: frames.RegisterFailed) -> Ended:
        """A registration the node refused ends the responder, and the ones it accepted are given
        up, so that a responder never serves fewer ops than its program asked for."""
        try:
            for reg_id in self.registrations.confirmed_ids():
                live.link.send(frames.deregister(reg_id))
        except EndSession:
            pass  # the refusal is what the responder ends with, whether or not the node still reads
        named = self.registrations.refused(refused.reg_ref)
        if named is not None and len(self.registrations) > 1:
            contract, group = named
            return EndedFailed(
                ServeError.one_registration_refused(
                    contract, group, refused.reason, refused.violations
                )
            )
        return EndedFailed(ServeError.registration_refused(refused.reason, refused.violations))

    def _charged(self, reg_id: str | None, attempt: AttemptRef | None) -> int | None:
        """The registration an invocation was charged to, none for one that names no registration
        the responder holds."""
        try:
            return self.registrations.charge(reg_id, attempt)
        except ChargeError as error:
            if error.fault is ChargeFault.UNREQUESTED:
                raise violated(SessionViolation(SessionViolationKind.CREDITS_UNREQUESTED)) from None
            if error.fault is ChargeFault.UNKNOWN:
                _LOG.warning("an invocation names a registration this responder does not hold")
            return None

    def _invoked(self, invoked: frames.Invoked) -> None:
        index = self._charged(invoked.reg_id, invoked.details.attempt)
        attempt = invoked.details.attempt
        try:
            if index is None:
                self.attempts.report_unrunnable(attempt, Failed.UNKNOWN_REGISTRATION)
                return
            handler = self.registrations.handler(index, invoked.op)
            if handler is None:
                self.attempts.report_unrunnable(attempt, Failed.NO_HANDLER)
            else:
                self.attempts.start(invoked, handler)
        except AttemptsError as error:
            _LOG.warning("an invocation was ignored: %s", error)

    def _unreadable(self, unreadable: frames.UnreadableInvocation) -> None:
        index = self._charged(unreadable.reg_id, unreadable.attempt)
        if unreadable.attempt is None:
            _LOG.warning("an invocation was dropped: %s", unreadable.fault)
            return
        failed = (
            Failed.UNKNOWN_REGISTRATION
            if index is None and unreadable.reg_id is not None
            else Failed.UNREADABLE_INVOCATION
        )
        try:
            self.attempts.report_unrunnable(unreadable.attempt, failed)
        except AttemptsError as error:
            _LOG.warning("an invocation was ignored: %s", error)

    def _acked(self, acked: frames.HeartbeatAck) -> None:
        if any(
            not live and self.registrations.holds(reg_id) for reg_id, live in acked.registrations
        ):
            raise EndSession(EndedBroken(RegistrationLost()))
        for attempt, status in acked.attempts:
            if isinstance(status, frames.AttemptCancelRequested):
                self.attempts.stop(attempt, Requested(status.reason))
            elif isinstance(status, frames.AttemptGone):
                self.attempts.gone(attempt)


class _Waiting:
    """What a Session loop waits for: the tasks that go on across turns of the loop, each
    re-armed once it was taken, and the timers that are made again every turn."""

    def __init__(self) -> None:
        self._tasks: dict[str, asyncio.Future[Any]] = {}
        self._timers: dict[str, asyncio.Future[None]] = {}

    def arm(self, name: str, make: Callable[[], Awaitable[Any]]) -> None:
        if name not in self._tasks:
            self._tasks[name] = asyncio.ensure_future(make())

    def forget(self, name: str) -> None:
        task = self._tasks.pop(name, None)
        if task is not None:
            task.cancel()

    def arm_timers(self, timers: dict[str, Awaitable[None]]) -> None:
        self._timers = {name: asyncio.ensure_future(timer) for name, timer in timers.items()}

    async def until_something_happens(self) -> None:
        await asyncio.wait(
            [*self._tasks.values(), *self._timers.values()], return_when=asyncio.FIRST_COMPLETED
        )
        pending = [timer for timer in self._timers.values() if not timer.done()]
        for timer in pending:
            timer.cancel()
        if pending:
            await asyncio.wait(pending)

    def taken(self, name: str) -> asyncio.Future[Any] | None:
        """The task that ended, which is armed again at the next turn."""
        task = self._tasks.get(name)
        if task is None or not task.done():
            return None
        del self._tasks[name]
        return task

    def timer_ended(self, name: str) -> bool:
        timer = self._timers.get(name)
        return timer is not None and timer.done() and not timer.cancelled()

    async def cancel_all(self) -> None:
        everything = [*self._tasks.values(), *self._timers.values()]
        for task in everything:
            task.cancel()
        if everything:
            await asyncio.wait(everything)
