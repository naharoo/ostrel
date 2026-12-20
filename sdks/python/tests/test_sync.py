"""The blocking sdk, used only through `ostrel.sync` and `ostrel`, against a fake node that runs on
a loop of its own: the thread of the test blocks in the sdk while the node answers."""

from __future__ import annotations

import asyncio
import signal
import threading
from typing import TYPE_CHECKING, Any

import pytest

import ostrel
from ostrel import sync
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.streaming import DROPPED_SENDER
from support import gateway as g
from support import session_frames as s
from support.ops import OP, OutOfStockError, broadcast_op, item_bytes, op_of
from support.serving import serving
from support.session_node import SessionNode
from support.streams import (
    chat_op,
    declared,
    granting,
    item,
    sent_cancel,
    sent_half_close,
    sent_item,
    upload_op,
    watch_op,
    written,
)
from support.threaded_node import SCENARIO_GRACE, ThreadedNode

if TYPE_CHECKING:
    from support.gateway import GatewayNode, Invocation

REQUEST = pb.Item(payload=b"order")


class BoomError(Exception):
    pass


async def one_answer(node: GatewayNode, *frames: pb.InvokeServerFrame) -> Invocation:
    invocation = await node.invoke()
    invocation.accept()
    for frame in frames:
        invocation.send(frame)
    return invocation


async def opened_with_credit(node: GatewayNode) -> Invocation:
    invocation = await node.invoke()
    invocation.respond()
    invocation.send(granting(2, 100))
    return invocation


def final_item(seq: int = 3) -> pb.InvokeServerFrame:
    return g.final(payload=item_bytes(seq=seq))


def client_of(node: ThreadedNode) -> sync.Ostrel:
    return sync.Ostrel.connect(node.config())


def sync_threads() -> list[threading.Thread]:
    return [thread for thread in threading.enumerate() if thread.name == "ostrel-sync"]


def test_a_blocking_call_returns_the_response_and_the_client_closes_with_its_thread() -> None:
    with ThreadedNode() as node:
        scene = node.play(lambda gateway: one_answer(gateway, final_item()))
        with client_of(node) as client:
            assert client.call(op_of(), REQUEST) == pb.Item(seq=3)
            assert len(sync_threads()) == 1
        scene.result(SCENARIO_GRACE)
    assert sync_threads() == []


def test_a_call_that_failed_raises_the_call_failed_of_the_asynchronous_sdk() -> None:
    with ThreadedNode() as node:
        scene = node.play(lambda gateway: one_answer(gateway, g.final(pb.REJECTED, executed=pb.NO)))
        with client_of(node) as client, pytest.raises(ostrel.CallFailed) as heard:
            client.call(op_of(), REQUEST)
        scene.result(SCENARIO_GRACE)
    assert heard.value.code is ostrel.OutcomeCode.REJECTED
    assert heard.value.executed is ostrel.Executed.NO


def test_an_error_the_op_declares_is_raised_as_the_class_the_op_declares() -> None:
    with ThreadedNode() as node:
        scene = node.play(lambda gateway: one_answer(gateway, declared()))
        with client_of(node) as client, pytest.raises(OutOfStockError):
            client.call(op_of(), REQUEST)
        scene.result(SCENARIO_GRACE)


def test_a_started_call_is_a_handle_whose_result_blocks_and_whose_call_id_is_an_attribute() -> None:
    with ThreadedNode() as node:
        scene = node.play(lambda gateway: one_answer(gateway, final_item(5)))
        with client_of(node) as client:
            handle = client.start(op_of(), REQUEST)
            assert handle.call_id == g.CALL
            assert handle.result() == pb.Item(seq=5)
        scene.result(SCENARIO_GRACE)


async def answer_rpcs(gateway: GatewayNode, *replies: Any) -> list[bytes]:  # noqa: ANN401
    heard = []
    for reply in replies:
        stream = await gateway.node.request()
        heard.append(await stream.message())
        stream.respond()
        stream.send(reply.SerializeToString())
        stream.finish(0)
    return heard


def standing() -> pb.CallStatus:
    return pb.CallStatus(call_id=g.CALL, op=OP, state=pb.COMPLETED)


def cancelled() -> pb.CancelResponse:
    return pb.CancelResponse(status=standing())


def test_cancelling_and_asking_for_the_status_of_a_call_are_blocking_rpcs() -> None:
    with ThreadedNode() as node:
        scene = node.play(
            lambda gateway: answer_rpcs(gateway, cancelled(), cancelled(), standing())
        )
        with client_of(node) as client:
            assert client.cancel(g.CALL, "no").state is ostrel.CallState.COMPLETED
            assert client.cancel_by_key(op_of(), "key").state is ostrel.CallState.COMPLETED
            assert client.call_status(g.CALL, include_result=True).call_id == g.CALL
        heard = scene.result(SCENARIO_GRACE)
    assert pb.CancelRequest.FromString(heard[0]).reason == "no"
    assert pb.CancelRequest.FromString(heard[1]).key.idempotency_key == "key"
    assert pb.GetCallRequest.FromString(heard[2]).include_result


def test_a_handle_cancels_its_call_with_a_blocking_rpc() -> None:
    async def scenario(gateway: GatewayNode) -> bytes:
        await one_answer(gateway)
        return (await answer_rpcs(gateway, cancelled()))[0]

    with ThreadedNode() as node:
        scene = node.play(scenario)
        with client_of(node) as client:
            client.start(op_of(), REQUEST).cancel("stop")
        assert pb.CancelRequest.FromString(scene.result(SCENARIO_GRACE)).reason == "stop"


def test_an_attachment_is_bridged_with_its_handle() -> None:
    async def scenario(gateway: GatewayNode) -> None:
        invocation = await gateway.attach()
        invocation.accept()
        invocation.send(final_item(8))

    with ThreadedNode() as node:
        scene = node.play(scenario)
        with client_of(node) as client:
            attachment = client.attach(op_of(), g.CALL)
            assert attachment.handle.call_id == g.CALL
            assert attachment.result() == pb.Item(seq=8)
        scene.result(SCENARIO_GRACE)


def branches_of(*groups: str) -> list[pb.InvokeServerFrame]:
    return [g.branch_frame(group, payload=item_bytes(seq=2)) for group in groups]


def test_the_branches_of_a_broadcast_are_iterated_and_a_finished_one_is_collected() -> None:
    async def scenario(gateway: GatewayNode) -> None:
        await one_answer(gateway, *branches_of("eu", "us"), g.final())
        finished = await gateway.attach()
        finished.respond()
        finished.send(g.final(branches=[g.branch("eu", payload=item_bytes(seq=2))]))
        collecting = await one_answer(gateway, *branches_of("eu"), g.final())
        assert collecting is not None

    with ThreadedNode() as node:
        scene = node.play(scenario)
        with client_of(node) as client:
            branches = client.branches(broadcast_op(), REQUEST)
            assert [result.group for result in branches] == ["eu", "us"]
            joined = client.attach_branches(broadcast_op(), g.CALL)
            assert isinstance(joined, ostrel.Collected)
            collected = client.collect(broadcast_op(), REQUEST)
            assert [result.group for result in collected.branches] == ["eu"]
        scene.result(SCENARIO_GRACE)


def test_a_running_broadcast_joined_by_attach_is_a_bridged_branch_iterator() -> None:
    async def scenario(gateway: GatewayNode) -> None:
        invocation = await gateway.attach()
        invocation.accept()
        for frame in [*branches_of("eu"), g.final()]:
            invocation.send(frame)

    with ThreadedNode() as node:
        scene = node.play(scenario)
        with client_of(node) as client:
            joined = client.attach_branches(broadcast_op(), g.CALL)
            assert not isinstance(joined, ostrel.Collected)
            assert [result.group for result in joined] == ["eu"]
        scene.result(SCENARIO_GRACE)


def test_a_server_stream_is_iterated_and_a_stream_request_and_a_channel_are_blocks() -> None:
    async def scenario(gateway: GatewayNode) -> None:
        await one_answer(gateway, item(b"a", 1), item(b"b", 2), g.final())
        uploading = await opened_with_credit(gateway)
        assert await written(uploading) == sent_item(1, b"up")
        assert await written(uploading) == sent_half_close(2)
        uploading.send(final_item(4))
        chatting = await opened_with_credit(gateway)
        chatting.send(item(b"hello", 1))
        assert await written(chatting) == sent_item(1, b"hi")
        chatting.send(g.final())

    with ThreadedNode() as node:
        scene = node.play(scenario)
        with client_of(node) as client:
            watching = client.request_stream(watch_op(), REQUEST)
            assert [message.payload for message in watching] == [b"a", b"b"]
            with client.stream_request(upload_op()) as upload:
                upload.send(pb.Item(payload=b"up"))
                upload.close()
                assert upload.result() == pb.Item(seq=4)
            with client.channel(chat_op()) as chat:
                chat.send(pb.Item(payload=b"hi"))
                assert next(chat) == pb.Item(payload=b"hello")
        scene.result(SCENARIO_GRACE)


class Stub:
    """The shape of a generated client: it keeps the client it was made over."""

    def __init__(self, client: ostrel.Ostrel) -> None:
        self._client = client

    async def create(self, request: pb.Item) -> pb.Item:
        return await self._client.call(op_of(), request)

    def watch(self, request: pb.Item) -> Any:  # noqa: ANN401
        return self._client.request_stream(watch_op(), request)


def test_the_client_of_a_generated_stub_blocks_and_hands_its_streams_over_bridged() -> None:
    with ThreadedNode() as node:
        scene = node.play(
            lambda gateway: _both(
                one_answer(gateway, final_item(6)), one_answer(gateway, item(b"x", 1), g.final())
            )
        )
        with client_of(node) as client:
            stub = client.client(Stub)
            assert stub.create(REQUEST) == pb.Item(seq=6)
            assert [message.payload for message in stub.watch(REQUEST)] == [b"x"]
        scene.result(SCENARIO_GRACE)


async def _both(*steps: Any) -> None:  # noqa: ANN401
    for step in steps:
        await step


def test_what_a_bridge_does_not_offer_is_refused() -> None:
    with ThreadedNode() as node:
        scene = node.play(lambda gateway: one_answer(gateway, final_item()))
        with client_of(node) as client:
            handle = client.start(op_of(), REQUEST)
            with pytest.raises(AttributeError):
                _ = handle._missing
            with pytest.raises(AttributeError):
                _ = handle._waiting
            with pytest.raises(AttributeError):
                _ = handle.nothing_of_the_kind
            with pytest.raises(TypeError, match="is not iterable"):
                iter(handle)
            with pytest.raises(TypeError, match="does not support __aenter__"), handle:
                pass
            handle.result()
        scene.result(SCENARIO_GRACE)


def send_then_fail(client: sync.Ostrel) -> None:
    with client.stream_request(upload_op()) as upload:
        upload.send(pb.Item(payload=b"up"))
        raise BoomError


def test_a_block_that_raises_leaves_the_stream_to_the_error() -> None:
    async def scenario(gateway: GatewayNode) -> None:
        opened = await opened_with_credit(gateway)
        assert await written(opened) == sent_item(1, b"up")
        assert await written(opened) == sent_cancel(DROPPED_SENDER)

    with ThreadedNode() as node:
        scene = node.play(scenario)
        with client_of(node) as client, pytest.raises(BoomError):
            send_then_fail(client)
        scene.result(SCENARIO_GRACE)


def test_a_client_whose_credential_is_refused_raises_the_token_error_and_leaves_no_thread() -> None:
    with ThreadedNode() as node:
        node.refuse_tokens = True
        with pytest.raises(ostrel.TokenError):
            client_of(node)
    assert sync_threads() == []


def test_a_blocking_method_called_from_a_running_loop_fails_before_it_waits() -> None:
    with ThreadedNode() as node:
        scene = node.play(lambda gateway: one_answer(gateway, final_item()))
        client = client_of(node)

        async def inside() -> None:
            with pytest.raises(sync.InsideEventLoopError):
                client.call(op_of(), REQUEST)
            with pytest.raises(sync.InsideEventLoopError):
                client.close()
            with pytest.raises(sync.InsideEventLoopError):
                sync.Ostrel.connect(node.config())

        asyncio.run(inside())
        assert len(sync_threads()) == 1
        assert client.call(op_of(), REQUEST) == pb.Item(seq=3)
        client.close()
        assert sync_threads() == []
        scene.result(SCENARIO_GRACE)


def test_a_closed_client_refuses_everything_and_closing_again_is_a_no_op() -> None:
    with ThreadedNode() as node:
        client = client_of(node)
        client.close()
        client.close()
        with pytest.raises(sync.ClosedError):
            client.call(op_of(), REQUEST)
        assert sync_threads() == []


def test_a_call_that_is_waited_on_when_the_client_closes_raises_closed() -> None:
    held = threading.Event()
    release = threading.Event()

    async def scenario(gateway: GatewayNode) -> None:
        await one_answer(gateway)
        held.set()
        await asyncio.get_running_loop().run_in_executor(None, release.wait, SCENARIO_GRACE)

    heard: list[BaseException] = []

    def calling(client: sync.Ostrel) -> None:
        try:
            client.call(op_of(), REQUEST)
        except BaseException as error:
            heard.append(error)

    with ThreadedNode() as node:
        scene = node.play(scenario)
        client = client_of(node)
        waiter = threading.Thread(target=calling, args=(client,), daemon=True)
        waiter.start()
        assert held.wait(SCENARIO_GRACE)
        client.close()
        waiter.join(SCENARIO_GRACE)
        release.set()
        scene.result(SCENARIO_GRACE)
    assert not waiter.is_alive()
    assert [type(error) for error in heard] == [sync.ClosedError]


def test_an_interrupt_of_the_waiting_thread_cancels_the_call_and_is_raised() -> None:
    held = threading.Event()

    async def scenario(gateway: GatewayNode) -> None:
        await one_answer(gateway)
        held.set()

    def interrupting() -> None:
        assert held.wait(SCENARIO_GRACE)
        signal.pthread_kill(threading.main_thread().ident or 0, signal.SIGINT)

    with ThreadedNode() as node:
        scene = node.play(scenario)
        interrupter = threading.Thread(target=interrupting)
        interrupter.start()
        with client_of(node) as client, pytest.raises(KeyboardInterrupt):
            client.call(op_of(), REQUEST)
        interrupter.join(SCENARIO_GRACE)
        scene.result(SCENARIO_GRACE)


async def serve_one_session(gateway: GatewayNode, *, until_stop: bool = True) -> None:
    session = await SessionNode.accept(gateway.node)
    session.send(s.welcome())
    await session.next_of("register")
    session.send(s.registered())
    await session.next_of("grant")
    if until_stop:
        await session.next_of("drain")
        session.send(s.drained())
        session.end()


def test_a_responder_runs_until_it_is_stopped_from_another_thread_and_drains() -> None:
    with ThreadedNode() as node:
        scene = node.play(serve_one_session)
        with client_of(node) as client:
            serve = client.serve(serving()).group("orders").capacity(2)
            assert serve.group("orders") is serve
            ready = serve.ready()
            running = threading.Thread(target=serve.run)
            running.start()
            ready.wait()
            serve.stop()
            running.join(SCENARIO_GRACE)
            assert not running.is_alive()
        scene.result(SCENARIO_GRACE)


def test_an_interrupt_of_the_thread_that_runs_a_responder_stops_it_and_drains_first() -> None:
    interrupted = threading.Event()

    def interrupting(ready: Any) -> None:  # noqa: ANN401
        ready.wait()
        interrupted.set()
        signal.pthread_kill(threading.main_thread().ident or 0, signal.SIGINT)

    with ThreadedNode() as node:
        scene = node.play(serve_one_session)
        with client_of(node) as client:
            serve = client.serve(serving()).group("orders").capacity(2)
            interrupter = threading.Thread(target=interrupting, args=(serve.ready(),))
            interrupter.start()
            with pytest.raises(KeyboardInterrupt):
                serve.run()
            interrupter.join(SCENARIO_GRACE)
            assert interrupted.is_set()
        scene.result(SCENARIO_GRACE)


def test_a_responder_the_node_refuses_raises_the_serve_error_at_ready_and_at_run() -> None:
    async def scenario(gateway: GatewayNode) -> None:
        session = await SessionNode.accept(gateway.node)
        session.send(s.welcome())
        await session.next_of("register")
        session.send(s.register_failed(violations=["no"]))

    with ThreadedNode() as node:
        scene = node.play(scenario)
        with client_of(node) as client:
            serve = client.serve(serving()).group("orders").capacity(2)
            ready = serve.ready()
            with pytest.raises(ostrel.ServeError):
                serve.run()
            with pytest.raises(ostrel.ServeError) as heard:
                ready.wait()
            assert heard.value.fault is ostrel.ServeFault.REGISTRATION_REFUSED
        scene.result(SCENARIO_GRACE)


def test_a_responder_stopped_after_its_client_closed_raises_closed() -> None:
    with ThreadedNode() as node:
        client = client_of(node)
        serve = client.serve(serving())
        client.close()
        with pytest.raises(sync.ClosedError):
            serve.stop()
        with pytest.raises(sync.ClosedError):
            serve.run()
