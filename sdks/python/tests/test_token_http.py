"""The HTTP request a token is asked for with, bounded by the clock a test moves."""

from __future__ import annotations

import asyncio
import json
import socket
from typing import TYPE_CHECKING
from urllib.parse import parse_qsl

import pytest

from ostrel import waits
from ostrel.config import ClientId, ClientSecret, ClientSecretCredentials, Endpoint
from ostrel.timing import Time
from ostrel.token import ClientTokens, EndpointUnreachableError, TokenForm
from ostrel.token_http import post_form, token_source
from support.aio import async_test, bounded
from support.http1 import HttpPeer
from support.manual_time import ManualTime
from support.tls import contexts

if TYPE_CHECKING:
    from pathlib import Path

FORM = TokenForm((("grant_type", "client_credentials"), ("client_secret", "a b&c=d/é")))


def endpoint(peer: HttpPeer, path: str = "/oauth2/token", scheme: str = "http") -> Endpoint:
    return Endpoint.parse(f"{scheme}://127.0.0.1:{peer.port}{path}")


@async_test
async def test_a_grant_is_posted_as_a_form_to_the_path_of_the_endpoint() -> None:
    async with HttpPeer.listen() as peer:
        asking = asyncio.ensure_future(post_form(endpoint(peer, "/issue?tenant=a"), FORM))
        request = await peer.request()
        assert (request.method, request.target) == ("POST", "/issue?tenant=a")
        assert request.headers["content-type"] == "application/x-www-form-urlencoded"
        assert request.headers["host"] == f"127.0.0.1:{peer.port}"
        assert request.headers["connection"] == "close"
        assert parse_qsl(request.body.decode("ascii"), strict_parsing=True) == list(FORM.fields)
        request.answer(200, b'{"access_token":"t","expires_in":9}')
        answer = await bounded("the answer", asking)
        assert (answer.status, answer.body) == (200, b'{"access_token":"t","expires_in":9}')


@async_test
async def test_the_status_of_an_error_answer_and_its_body_are_handed_on() -> None:
    async with HttpPeer.listen() as peer:
        asking = asyncio.ensure_future(post_form(endpoint(peer), FORM))
        (await peer.request()).answer(401, b'{"error":"invalid_client"}', reason="Unauthorized")
        answer = await bounded("the answer", asking)
        assert (answer.status, answer.body) == (401, b'{"error":"invalid_client"}')


@async_test
async def test_a_chunked_body_is_read_whole() -> None:
    async with HttpPeer.listen() as peer:
        asking = asyncio.ensure_future(post_form(endpoint(peer), FORM))
        raw = (
            b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n"
            b"a\r\n0123456789\r\n3;ext=1\r\nabc\r\n0\r\n\r\n"
        )
        (await peer.request()).reply(raw)
        assert (await bounded("the answer", asking)).body == b"0123456789abc"


@async_test
async def test_a_body_with_no_length_ends_where_the_connection_does() -> None:
    async with HttpPeer.listen() as peer:
        asking = asyncio.ensure_future(post_form(endpoint(peer), FORM))
        (await peer.request()).reply(b"HTTP/1.1 200 OK\r\n\r\nuntil the end")
        assert (await bounded("the answer", asking)).body == b"until the end"


@async_test
async def test_an_answer_with_no_body_at_all_is_an_empty_body() -> None:
    async with HttpPeer.listen() as peer:
        asking = asyncio.ensure_future(post_form(endpoint(peer), FORM))
        (await peer.request()).reply(b"HTTP/1.1 204 No Content\r\n\r\n")
        answer = await bounded("the answer", asking)
        assert (answer.status, answer.body) == (204, b"")


@pytest.mark.parametrize(
    "raw",
    [
        b"",
        b"garbage\r\n\r\n",
        b"HTTP/1.1 abc OK\r\n\r\n",
        b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nshort",
        b"HTTP/1.1 200 OK\r\ncontent-length: ten\r\n\r\n",
        b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n4\r\nwx",
        b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nzz\r\n",
        b"HTTP/1.1 200 OK\r\nbroken header\r\n\r\n",
    ],
)
@async_test
async def test_an_answer_that_is_no_http_response_is_an_unreachable_endpoint(raw: bytes) -> None:
    async with HttpPeer.listen() as peer:
        asking = asyncio.ensure_future(post_form(endpoint(peer), FORM))
        (await peer.request()).reply(raw)
        with pytest.raises(EndpointUnreachableError) as raised:
            await bounded("the failure", asking)
        assert raised.value.is_transient()


@async_test
async def test_an_endpoint_that_closes_without_a_word_is_unreachable() -> None:
    async with HttpPeer.listen() as peer:
        asking = asyncio.ensure_future(post_form(endpoint(peer), FORM))
        (await peer.request()).close()
        with pytest.raises(EndpointUnreachableError):
            await bounded("the failure", asking)


@async_test
async def test_an_endpoint_nobody_listens_at_is_unreachable() -> None:
    reserved = socket.socket()
    reserved.bind(("127.0.0.1", 0))
    try:
        target = Endpoint.parse(f"http://127.0.0.1:{reserved.getsockname()[1]}/oauth2/token")
        with pytest.raises(EndpointUnreachableError) as raised:
            await bounded("the refusal", post_form(target, FORM))
        assert raised.value.is_transient()
    finally:
        reserved.close()


@async_test
async def test_a_tls_endpoint_is_verified_against_the_authority_of_the_client(
    tmp_path: Path,
) -> None:
    server, client = contexts(tmp_path)
    async with HttpPeer.listen(tls=server) as peer:
        asking = asyncio.ensure_future(
            post_form(
                Endpoint.parse(f"https://localhost:{peer.port}/oauth2/token"), FORM, tls=client
            )
        )
        (await peer.request()).answer(200, b"{}")
        assert (await bounded("the answer", asking)).status == 200


@async_test
async def test_a_tls_endpoint_whose_certificate_is_not_trusted_is_unreachable(
    tmp_path: Path,
) -> None:
    server, _client = contexts(tmp_path)
    (tmp_path / "other").mkdir()
    _other, stranger = contexts(tmp_path / "other")
    async with HttpPeer.listen(tls=server) as peer:
        target = Endpoint.parse(f"https://localhost:{peer.port}/oauth2/token")
        with pytest.raises(EndpointUnreachableError):
            await bounded("the refusal", post_form(target, FORM, tls=stranger))


@async_test
async def test_a_request_the_endpoint_never_answers_ends_when_its_bound_does() -> None:
    clock = ManualTime()
    async with HttpPeer.listen() as peer:
        source = token_source(endpoint(peer), None, Time(clock))
        asking = asyncio.ensure_future(source.ask(FORM))
        held = await peer.request()
        await clock.until_asleep(waits.TOKEN_REQUEST)
        clock.advance(9.5)
        assert clock.asleep(waits.TOKEN_REQUEST) == 1
        clock.advance(0.5)
        with pytest.raises(EndpointUnreachableError, match="not answered in time") as raised:
            await bounded("the bound to end the request", asking)
        assert raised.value.is_transient()
        held.close()


@async_test
async def test_an_answer_that_is_there_in_time_is_never_cut_by_the_bound() -> None:
    clock = ManualTime()
    async with HttpPeer.listen() as peer:
        source = token_source(endpoint(peer), None, Time(clock))
        asking = asyncio.ensure_future(source.ask(FORM))
        (await peer.request()).answer(200, b"{}")
        assert (await bounded("the answer", asking)).status == 200
        assert clock.started(waits.TOKEN_REQUEST) <= 1
        assert clock.asleep(waits.TOKEN_REQUEST) == 0


@async_test
async def test_a_token_source_reads_the_assertion_file_it_is_asked_for(tmp_path: Path) -> None:
    (tmp_path / "assertion").write_bytes(b"a.b.c\n")
    source = token_source(
        Endpoint.parse("http://127.0.0.1:1/oauth2/token"), None, Time(ManualTime())
    )
    assert await source.read_file(tmp_path / "assertion") == b"a.b.c\n"
    with pytest.raises(FileNotFoundError):
        await source.read_file(tmp_path / "absent")


@async_test
async def test_a_client_gets_its_token_from_an_endpoint_over_http() -> None:
    async with HttpPeer.listen() as peer:
        credentials = ClientSecretCredentials(ClientId.parse("billing"), ClientSecret("s3cr3t"))
        clock = ManualTime()
        tokens = ClientTokens(
            credentials, token_source(endpoint(peer), None, Time(clock)), Time(clock)
        )
        getting = asyncio.ensure_future(tokens.token())
        request = await peer.request()
        assert dict(parse_qsl(request.body.decode("ascii"))) == {
            "grant_type": "client_credentials",
            "client_id": "billing",
            "client_secret": "s3cr3t",
        }
        request.answer(200, json.dumps({"access_token": "tok", "expires_in": 90}).encode())
        assert (await bounded("the token", getting)).expose() == "tok"


@async_test
async def test_a_tls_endpoint_is_verified_against_the_system_roots_when_none_is_named(
    tmp_path: Path,
) -> None:
    server, _client = contexts(tmp_path)
    async with HttpPeer.listen(tls=server) as peer:
        target = Endpoint.parse(f"https://localhost:{peer.port}/oauth2/token")
        with pytest.raises(EndpointUnreachableError, match="CERTIFICATE_VERIFY_FAILED"):
            await bounded("the refusal", post_form(target, FORM))
