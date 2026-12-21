"""What a caller reaches by `import ostrel` alone: a configuration is built, a client connects, a
call succeeds, one fails and is caught, and a snapshot is read. The sdk side of the test names
nothing that is not exported from the root; the node and the wire messages are the test's own."""

from __future__ import annotations

import asyncio
import json

import pytest

import ostrel
from ostrel.gateway.v1 import gateway_pb2 as pb
from support import gateway as g
from support.aio import async_test, bounded
from support.environment import FakeEnvironment
from support.gateway import GatewayNode
from support.http1 import HttpPeer
from support.manual_time import ManualTime
from support.peer import ScriptedPeer

OP = "acme.orders.v1.Orders/Create"
HASH = "sha256:" + "ab" * 32


def create() -> ostrel.UnaryOp[pb.Item, pb.Item, ostrel.DeclaredError]:
    return ostrel.UnaryOp(
        id=OP,
        content_hash=HASH,
        request_type_name="acme.orders.v1.CreateRequest",
        request=pb.Item,
        response=pb.Item,
        errors=(),
    )


def configured(peer: ScriptedPeer, tokens: HttpPeer) -> ostrel.Config:
    credentials = ostrel.ClientSecretCredentials(
        ostrel.ClientId.parse("billing"), ostrel.ClientSecret("s3cr3t")
    )
    endpoint = ostrel.Endpoint.parse(f"http://{peer.listening.host}:{peer.listening.port}")
    token_endpoint = ostrel.Endpoint.parse(f"http://127.0.0.1:{tokens.port}/oauth2/token")
    return ostrel.Config.new(endpoint, credentials).with_token_endpoint(token_endpoint)


@async_test
async def test_a_caller_configures_connects_calls_catches_a_failure_and_reads_a_snapshot() -> None:
    async with ScriptedPeer.listen() as peer, HttpPeer.listen() as tokens:
        connecting = asyncio.ensure_future(
            ostrel.Ostrel.connect(configured(peer, tokens), time=ostrel.Time(ManualTime()))
        )
        grant = json.dumps({"access_token": "tok", "expires_in": 900}).encode()
        (await tokens.request()).answer(200, grant)
        client = await bounded("the client", connecting)

        calling = asyncio.ensure_future(client.call(create(), pb.Item(payload=b"a")))
        node = GatewayNode(await bounded("a connection", peer.connection()))
        invocation = await bounded("the first invoke", node.invoke())
        invocation.accept()
        invocation.send(g.final(payload=pb.Item(seq=7).SerializeToString()))
        assert await bounded("the response", calling) == pb.Item(seq=7)

        failing = asyncio.ensure_future(client.call(create(), pb.Item(payload=b"b")))
        refused = await bounded("the second invoke", node.invoke())
        refused.accept()
        refused.send(g.final(pb.REJECTED, executed=pb.NO))
        with pytest.raises(ostrel.CallFailed) as heard:
            await bounded("the failure", failing)
        assert heard.value.code is ostrel.OutcomeCode.REJECTED
        assert heard.value.executed is ostrel.Executed.NO

        asking = asyncio.ensure_future(client.call_status(g.CALL))
        status = await bounded("the request", node.node.request())
        pb.GetCallRequest.FromString(await bounded("the status message", status.message()))
        status.respond()
        status.send(pb.CallStatus(call_id=g.CALL, op=OP, state=pb.COMPLETED).SerializeToString())
        status.finish(0)
        snapshot = await bounded("the snapshot", asking)
        assert isinstance(snapshot, ostrel.CallSnapshot)
        assert snapshot.state is ostrel.CallState.COMPLETED
        await bounded("the close", client.aclose())


@async_test
async def test_a_credential_the_token_endpoint_refuses_is_caught_as_a_token_error() -> None:
    async with ScriptedPeer.listen() as peer, HttpPeer.listen() as tokens:
        connecting = asyncio.ensure_future(
            ostrel.Ostrel.connect(configured(peer, tokens), time=ostrel.Time(ManualTime()))
        )
        (await tokens.request()).answer(401, b'{"error":"invalid_client"}', reason="Unauthorized")
        with pytest.raises(ostrel.TokenError):
            await bounded("the failure", connecting)


def test_a_configuration_that_names_no_endpoint_is_caught_as_a_config_error() -> None:
    with pytest.raises(ostrel.ConfigError):
        ostrel.Settings().resolve(FakeEnvironment().environment())
