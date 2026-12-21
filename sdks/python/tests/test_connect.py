"""A client made from a configuration: it authenticates before its first call and closes with it."""

from __future__ import annotations

import asyncio
import json
from typing import TYPE_CHECKING

import pytest

from ostrel import Ostrel
from ostrel.config import (
    ClientId,
    ClientSecret,
    ClientSecretCredentials,
    Config,
    Endpoint,
)
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import CallFailed, Executed, OutcomeCode
from ostrel.pool import AuthorityUnreadableError
from ostrel.timing import Time
from ostrel.token import RefusedError
from support import gateway as g
from support.aio import async_test, bounded
from support.gateway import GatewayNode
from support.http1 import HttpPeer
from support.manual_time import ManualTime
from support.ops import item_bytes, op_of
from support.peer import ScriptedPeer
from support.tls import contexts
from support.wired import Wired

if TYPE_CHECKING:
    from pathlib import Path

    from support.http1 import HttpRequest

REQUEST = pb.Item(payload=b"order")


def configured(gateway: ScriptedPeer, tokens: HttpPeer) -> Config:
    credentials = ClientSecretCredentials(ClientId.parse("billing"), ClientSecret("s3cr3t"))
    endpoint = Endpoint.parse(f"http://{gateway.listening.host}:{gateway.listening.port}")
    token_endpoint = Endpoint.parse(f"http://127.0.0.1:{tokens.port}/oauth2/token")
    return Config.new(endpoint, credentials).with_token_endpoint(token_endpoint)


def grant(request: HttpRequest, token: str = "tok-first") -> None:  # noqa: S107
    request.answer(200, json.dumps({"access_token": token, "expires_in": 900}).encode())


@async_test
async def test_a_client_has_its_first_token_before_it_returns_and_calls_with_it() -> None:
    async with ScriptedPeer.listen() as peer, HttpPeer.listen() as tokens:
        connecting = asyncio.ensure_future(
            Ostrel.connect(configured(peer, tokens), time=Time(ManualTime()))
        )
        grant(await tokens.request())
        ostrel = await bounded("the client", connecting)
        calling = asyncio.ensure_future(ostrel.call(op_of(), REQUEST))
        invocation = await GatewayNode(await bounded("a connection", peer.connection())).invoke()
        assert invocation.metadata["authorization"] == "Bearer tok-first"
        invocation.accept()
        invocation.send(g.final(payload=item_bytes(seq=3)))
        assert await bounded("the response", calling) == pb.Item(seq=3)
        await ostrel.aclose()


@async_test
async def test_a_credential_the_token_endpoint_refuses_is_known_before_the_first_call() -> None:
    async with ScriptedPeer.listen() as peer, HttpPeer.listen() as tokens:
        connecting = asyncio.ensure_future(
            Ostrel.connect(configured(peer, tokens), time=Time(ManualTime()))
        )
        (await tokens.request()).answer(401, b'{"error":"invalid_client"}', reason="Unauthorized")
        with pytest.raises(RefusedError):
            await bounded("the failure", connecting)
        assert peer.connections_made() == 0


@async_test
async def test_a_certificate_authority_that_cannot_be_read_is_refused_when_connecting(
    tmp_path: Path,
) -> None:
    async with ScriptedPeer.listen() as peer, HttpPeer.listen() as tokens:
        config = configured(peer, tokens).with_certificate_authority(tmp_path / "missing.pem")
        tls = Endpoint.parse(f"https://{peer.listening.host}:{peer.listening.port}")
        with pytest.raises(AuthorityUnreadableError):
            await bounded(
                "the failure",
                Ostrel.connect(
                    Config(
                        tls,
                        config.token_endpoint,
                        config.credentials,
                        config.certificate_authority,
                        config.bounds,
                    ),
                    time=Time(ManualTime()),
                ),
            )


@async_test
async def test_a_closed_client_makes_no_more_calls() -> None:
    async with ScriptedPeer.listen() as peer, HttpPeer.listen() as tokens:
        connecting = asyncio.ensure_future(
            Ostrel.connect(configured(peer, tokens), time=Time(ManualTime()))
        )
        grant(await tokens.request())
        async with await bounded("the client", connecting) as ostrel:
            pass
        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", ostrel.call(op_of(), REQUEST))
        assert (raised.value.code, raised.value.executed) == (OutcomeCode.UNAVAILABLE, Executed.NO)
        assert peer.connections_made() == 0


@async_test
async def test_a_client_verifies_a_gateway_against_its_certificate_authority_file(
    tmp_path: Path,
) -> None:
    server, _client = contexts(tmp_path)
    async with ScriptedPeer.listen(server) as peer, HttpPeer.listen() as tokens:
        plain = configured(peer, tokens)
        config = Config(
            Endpoint.parse(f"https://{peer.listening.host}:{peer.listening.port}"),
            plain.token_endpoint,
            plain.credentials,
            tmp_path / "node.pem",
            plain.bounds,
        )
        connecting = asyncio.ensure_future(Ostrel.connect(config, time=Time(ManualTime())))
        grant(await tokens.request())
        async with await bounded("the client", connecting) as ostrel:
            calling = asyncio.ensure_future(ostrel.call(op_of(), REQUEST))
            invocation = await GatewayNode(
                await bounded("a connection", peer.connection())
            ).invoke()
            invocation.accept()
            invocation.send(g.final(payload=item_bytes(seq=5)))
            assert await bounded("the response", calling) == pb.Item(seq=5)


@async_test
async def test_a_client_over_a_gateway_it_did_not_connect_has_nothing_to_close() -> None:
    async with ScriptedPeer.listen() as peer:
        await Wired(peer).ostrel().aclose()
