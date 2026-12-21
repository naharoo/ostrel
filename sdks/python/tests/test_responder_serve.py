from __future__ import annotations

import asyncio
import inspect
from pathlib import Path

import pytest

from ostrel import waits
from ostrel.bounds import Bounds
from ostrel.gateway_rpcs import RpcFailed
from ostrel.outcome import ProtocolViolation, RpcCode, Violation
from ostrel.responder.registration import RegistrationError, RegistrationFault
from ostrel.responder.serve import (
    Serve,
    session_open_bound,
    transient,
    with_responder_labels,
)
from ostrel.responder.serve_error import ServeError, ServeFault
from ostrel.token import AssertionEmptyError, EndpointUnreachableError, TokenError
from support import session_frames as s
from support.aio import async_test, bounded, eventually
from support.handlers_kit import CANCEL, CREATE, QUOTE, handlers
from support.peer import ScriptedPeer
from support.serving import (
    accepted,
    grant_of,
    next_session,
    registered,
    responder,
    run,
    serving,
)
from support.session_node import SessionNode
from support.wired import Wired

# ---- what a responder is checked for before it reaches the node


@async_test
async def test_a_responder_without_a_group_is_refused_before_it_reaches_the_node() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, Serve(wired.gateway, serving()).capacity(1))

        error = await running.outcome()

        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.REGISTRATION
        assert error.cause is not None
        assert peer.connections_made() == 0


@async_test
async def test_a_second_registration_of_one_contract_in_one_group_is_refused_before_the_node() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = responder(wired).and_serve(serving()).group("orders").capacity(1)
        running = run(wired, serve)

        error = await running.outcome()

        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.REGISTRATION
        assert peer.connections_made() == 0


@async_test
async def test_the_ops_of_a_responder_are_checked_against_its_handlers_before_the_node() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired).only([CANCEL]))

        error = await running.outcome()

        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.REGISTRATION
        assert isinstance(error.cause, RegistrationError)
        assert error.cause.fault is RegistrationFault.IN_REGISTRATION
        assert error.cause.source is not None
        assert error.cause.source.fault is RegistrationFault.OP_NOT_HANDLED
        assert peer.connections_made() == 0


@async_test
async def test_the_shutdown_of_a_responder_refused_before_it_ran_is_given_up() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        release = asyncio.Event()

        async def waiting() -> None:
            await release.wait()

        shutdown = waiting()
        serve = Serve(wired.gateway, serving()).capacity(1)

        with pytest.raises(ServeError):
            await bounded("the refusal", serve.run_until(shutdown))

        await eventually(
            "the shutdown to be given up",
            lambda: inspect.getcoroutinestate(shutdown) == inspect.CORO_CLOSED,
        )


# ---- the labels of a responder


def test_the_labels_of_the_responder_come_first_and_a_registration_keeps_its_own_value() -> None:
    assert with_responder_labels(
        [("zone", "a"), ("tier", "gold")], [("zone", "b"), ("shard", "1")]
    ) == [("tier", "gold"), ("zone", "b"), ("shard", "1")]


@async_test
async def test_a_label_of_the_whole_responder_is_in_every_register() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = (
            responder(wired, handlers(CREATE))
            .and_serve(handlers(QUOTE, content_hash="sha256:" + "cd" * 32))
            .group("quotes")
            .capacity(1)
            .responder_label("zone", "eu")
            .label("shard", "7")
        )
        running = run(wired, serve)
        node = await accepted(wired)
        node.send(s.welcome())

        orders = (await node.next_of("register")).register
        quotes = (await node.next_of("register")).register

        assert dict(orders.labels) == {"zone": "eu"}
        assert dict(quotes.labels) == {"zone": "eu", "shard": "7"}
        await running.abandon()


# ---- ready


@async_test
async def test_the_ready_signal_completes_once_the_node_accepted_every_registration() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = responder(wired)
        ready = serve.ready()
        running = run(wired, serve)
        waiting = asyncio.ensure_future(ready.wait())
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")

        assert not waiting.done()
        node.send(s.registered())

        await bounded("the ready signal", waiting)
        await running.abandon()


@async_test
async def test_the_ready_signal_fails_with_the_refusal_that_ends_the_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = responder(wired)
        ready = serve.ready()
        running = run(wired, serve)
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")

        node.send(s.register_failed(violations=["no"]))

        with pytest.raises(ServeError) as heard:
            await bounded("the ready signal", ready.wait())
        assert heard.value.fault is ServeFault.REGISTRATION_REFUSED
        assert await running.outcome() is heard.value


@async_test
async def test_the_ready_signal_fails_with_the_build_refusal_of_a_responder_that_never_ran() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = Serve(wired.gateway, serving())
        ready = serve.ready()
        running = run(wired, serve)

        with pytest.raises(ServeError) as heard:
            await bounded("the ready signal", ready.wait())

        assert heard.value.fault is ServeFault.REGISTRATION
        assert await running.outcome() is heard.value


@async_test
async def test_the_ready_signal_fails_when_the_responder_is_stopped_before_it_was_ready() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = responder(wired)
        ready = serve.ready()
        running = run(wired, serve)
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")

        running.shut_down()
        await node.next_of("drain")
        node.send(s.drained())
        node.end()

        with pytest.raises(ServeError) as heard:
            await bounded("the ready signal", ready.wait())
        assert heard.value.fault is ServeFault.STOPPED_BEFORE_READY
        assert await running.outcome() is None


@async_test
async def test_the_ready_signal_of_a_responder_that_was_dropped_unrun_fails() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = responder(wired)
        ready = serve.ready()

        del serve

        with pytest.raises(ServeError) as heard:
            await bounded("the ready signal", ready.wait())
        assert heard.value.fault is ServeFault.STOPPED_BEFORE_READY


@async_test
async def test_asking_for_the_signal_again_fails_the_one_given_before() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = responder(wired)
        first = serve.ready()

        serve.ready()

        with pytest.raises(ServeError) as heard:
            await bounded("the first signal", first.wait())
        assert heard.value.fault is ServeFault.STOPPED_BEFORE_READY


@async_test
async def test_the_ready_signal_waits_through_a_session_that_broke_and_completes_on_the_next() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        serve = responder(wired)
        ready = serve.ready()
        running = run(wired, serve)
        connection = await bounded("a connection", peer.connection())
        first = await SessionNode.accept(connection)
        first.send(s.welcome())
        await first.next_of("register")
        first.end(RpcCode.UNAVAILABLE.value, "going away")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)
        second.send(s.welcome())
        await second.next_of("register")
        waiting = asyncio.ensure_future(ready.wait())

        assert not waiting.done()
        second.send(s.registered())

        await bounded("the ready signal", waiting)
        await running.abandon()


# ---- reconnecting


@async_test
async def test_a_responder_whose_session_broke_reconnects_after_the_backoff_and_resumes() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection
        first.end(RpcCode.UNAVAILABLE.value, "going away")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)

        wired.clock.advance(0.1)
        second = await next_session(connection)

        assert second.hello.hello.resume.previous_session_id == s.SESSION
        assert [register.reg_id for register in second.hello.hello.resume.registrations] == [s.REG]
        await running.abandon()


@async_test
async def test_a_go_away_sends_the_responder_to_another_node_after_the_wait_it_names() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection

        first.send(s.go_away(5.0))
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(4.9)
        assert wired.clock.asleep(waits.RECONNECT_BACKOFF) == 1
        wired.clock.advance(0.1)

        second = await next_session(connection)
        assert second.hello.hello.resume.previous_session_id == s.SESSION
        await running.abandon()


@async_test
async def test_a_node_that_is_silent_for_the_lease_is_left() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection
        for _ in range(3):
            await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)
            wired.clock.advance(10.0)
            if _ < 2:
                await first.next_of("heartbeat")

        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)

        second = await next_session(connection)
        assert second.hello.hello.resume.previous_session_id == s.SESSION
        await running.abandon()


@async_test
async def test_a_result_nobody_accepted_before_the_session_broke_is_sent_again_on_the_next() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection
        first.send(s.invocation(payload=b"kept"))
        await first.next_of("result")
        first.end(RpcCode.UNAVAILABLE.value, "going away")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)
        second.send(s.welcome())
        second.send(s.registered())

        result = await second.next_of("result")

        assert (result.result.ref, result.result.payload) == (s.attempt(), b"kept")
        await running.abandon()


@async_test
async def test_an_attempt_a_welcome_says_ended_while_the_session_was_down_is_never_answered() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection
        first.send(s.invocation())
        await first.next_of("result")
        first.end(RpcCode.UNAVAILABLE.value, "going away")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)

        second.send(s.welcome(gone=[s.attempt()]))
        second.send(s.registered())
        granted = await second.next_of("grant")
        beat = await second.next_of("heartbeat")

        assert grant_of(granted) == (s.REG, 2)
        assert list(beat.heartbeat.in_flight) == []
        await running.abandon()


# ---- refusals that end the responder, and the ones that do not


@async_test
async def test_a_node_that_refuses_the_session_for_good_ends_the_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)

        node.end(RpcCode.PERMISSION_DENIED.value, "no")

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert (error.fault, error.code) == (ServeFault.REFUSED, RpcCode.PERMISSION_DENIED)
        assert str(error) == "the node refused the session PermissionDenied: no"


@async_test
async def test_a_node_that_ends_an_open_session_for_good_ends_the_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.end(RpcCode.PERMISSION_DENIED.value, "revoked")

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert (error.fault, error.code) == (ServeFault.REFUSED, RpcCode.PERMISSION_DENIED)


@async_test
async def test_a_session_the_node_ended_unauthenticated_is_reopened_with_a_renewed_token() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection

        first.end(RpcCode.UNAUTHENTICATED.value, "expired")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)

        assert first.headers["authorization"] == "Bearer tok-1"
        assert second.headers["authorization"] == "Bearer tok-2"
        await running.abandon()


@async_test
async def test_an_unauthenticated_end_again_after_the_renewal_ends_the_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection
        first.end(RpcCode.UNAUTHENTICATED.value, "expired")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)
        second.send(s.welcome())
        second.send(s.registered())
        await second.next_of("grant")

        second.end(RpcCode.UNAUTHENTICATED.value, "still expired")

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert (error.fault, error.code) == (ServeFault.REFUSED, RpcCode.UNAUTHENTICATED)


@async_test
async def test_a_session_that_stayed_open_on_the_renewed_token_is_renewed_again() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection
        first.end(RpcCode.UNAUTHENTICATED.value, "expired")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)
        second.send(s.welcome())
        second.send(s.registered())
        await second.next_of("grant")
        await second.next_of("heartbeat")
        for _ in range(6):
            await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)
            wired.clock.advance(10.0)
            await second.next_of("heartbeat")
            second.send(s.heartbeat_ack())

        second.end(RpcCode.UNAUTHENTICATED.value, "expired again")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        third = await next_session(connection)

        assert third.headers["authorization"] == "Bearer tok-3"
        await running.abandon()


@async_test
async def test_credentials_the_token_endpoint_refuses_end_the_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.failure = AssertionEmptyError(Path("/a"))
        running = run(wired, responder(wired))

        error = await running.outcome()

        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.NO_TOKEN
        assert isinstance(error.cause, AssertionEmptyError)


# ---- what is worth opening a session for again


def test_the_bound_of_a_session_nobody_answers_doubles_up_to_the_cap() -> None:
    bounds = Bounds()
    assert [session_open_bound(unanswered, bounds) for unanswered in range(5)] == [
        2.0,
        4.0,
        8.0,
        10.0,
        10.0,
    ]


def test_the_bound_of_a_session_follows_the_settings_of_the_client() -> None:
    bounds = Bounds().with_session_open(1.0, 3.0)
    assert [session_open_bound(unanswered, bounds) for unanswered in range(4)] == [
        1.0,
        2.0,
        3.0,
        3.0,
    ]


def test_only_what_a_later_attempt_may_pass_is_worth_opening_a_session_for_again() -> None:
    transient(RpcFailed(no_node_answered=True))
    transient(RpcFailed(unwritten="never written"))
    transient(RpcFailed(refusal=(RpcCode.UNAVAILABLE, "busy")))
    transient(RpcFailed(token_error=EndpointUnreachableError("later")))
    with pytest.raises(ServeError) as refused:
        transient(RpcFailed(refusal=(RpcCode.PERMISSION_DENIED, "no")))
    assert (refused.value.fault, refused.value.code) == (
        ServeFault.REFUSED,
        RpcCode.PERMISSION_DENIED,
    )


def test_a_token_error_that_nothing_says_may_pass_is_not_worth_trying_again() -> None:
    with pytest.raises(ServeError) as refused:
        transient(RpcFailed(token_error=TokenError("later")))
    assert refused.value.fault is ServeFault.NO_TOKEN


def test_a_token_that_can_never_be_had_ends_the_responder() -> None:
    cause = AssertionEmptyError(Path("/a"))
    with pytest.raises(ServeError) as refused:
        transient(RpcFailed(token_error=cause))
    assert (refused.value.fault, refused.value.cause) == (ServeFault.NO_TOKEN, cause)


def test_a_gateway_that_breaks_the_call_protocol_opening_a_session_is_an_internal_refusal() -> None:
    violation = ProtocolViolation(Violation.FINAL_WITHOUT_OUTCOME)
    with pytest.raises(ServeError) as refused:
        transient(RpcFailed(violation=violation))
    assert (refused.value.fault, refused.value.code) == (ServeFault.REFUSED, RpcCode.INTERNAL)
    assert str(refused.value) == f"the node refused the session Internal: {violation}"
    assert refused.value.message == violation.message
    assert refused.value.message != str(refused.value)
