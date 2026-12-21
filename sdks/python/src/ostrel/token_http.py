"""The HTTP request a token is asked for with: one POST of a form per grant.

The request is HTTP/1.1 with `Connection: close` over a socket of its own, so it can be cancelled by
closing it, and carries no state from one grant to the next.
"""

from __future__ import annotations

import asyncio
import ssl
from typing import TYPE_CHECKING
from urllib.parse import urlencode, urlsplit

from ostrel import waits
from ostrel.timing import Elapsed
from ostrel.token import EndpointAnswer, EndpointUnreachableError, TokenForm, TokenSource

if TYPE_CHECKING:
    from pathlib import Path

    from ostrel.config import Endpoint
    from ostrel.timing import Time

TOKEN_REQUEST_TIMEOUT = 10.0
"""How long one request to the token endpoint may take. A responder's session goes on serving while
one is outstanding and a caller's rpc waits for it, so an endpoint that never answers must end as
unreachable."""

_NOT_ANSWERED_IN_TIME = "the request was not answered in time"
_FAILURES = (OSError, asyncio.IncompleteReadError, asyncio.LimitOverrunError, ValueError)


async def post_form(
    endpoint: Endpoint, form: TokenForm, *, tls: ssl.SSLContext | None = None
) -> EndpointAnswer:
    """Posts `form` to `endpoint` and answers what the endpoint said, whatever its status.

    A request that cannot be made or an answer that is no HTTP response is
    `EndpointUnreachableError`. `tls` is the context a TLS endpoint is verified with, the default
    one when none is given.
    """
    parts = urlsplit(endpoint.text)
    target = (parts.path or "/") + (f"?{parts.query}" if parts.query else "")
    body = urlencode(form.fields).encode("ascii")
    head = (
        f"POST {target} HTTP/1.1\r\n"
        f"Host: {parts.netloc}\r\n"
        "Content-Type: application/x-www-form-urlencoded\r\n"
        f"Content-Length: {len(body)}\r\n"
        "Connection: close\r\n\r\n"
    ).encode("ascii")
    writer: asyncio.StreamWriter | None = None
    try:
        context = (tls or ssl.create_default_context()) if endpoint.is_tls else None
        reader, writer = await asyncio.open_connection(
            endpoint.host,
            endpoint.port,
            ssl=context,
            server_hostname=endpoint.host if context else None,
        )
        writer.write(head + body)
        await writer.drain()
        return await _read_answer(reader)
    except _FAILURES as error:
        raise EndpointUnreachableError(str(error) or type(error).__name__) from error
    finally:
        if writer is not None:
            writer.close()


async def _read_answer(reader: asyncio.StreamReader) -> EndpointAnswer:
    lines = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
    version, _, rest = lines[0].partition(" ")
    if not version.startswith("HTTP/"):
        message = "the endpoint's answer is no HTTP response"
        raise ValueError(message)
    status = int(rest.partition(" ")[0])
    headers: dict[str, str] = {}
    for line in lines[1:]:
        if line:
            name, separator, value = line.partition(":")
            if not separator:
                message = "the endpoint's answer has a header with no name"
                raise ValueError(message)
            headers[name.strip().lower()] = value.strip()
    if headers.get("transfer-encoding", "").lower() == "chunked":
        return EndpointAnswer(status, await _read_chunks(reader))
    if "content-length" in headers:
        return EndpointAnswer(status, await reader.readexactly(int(headers["content-length"])))
    return EndpointAnswer(status, await reader.read())


async def _read_chunks(reader: asyncio.StreamReader) -> bytes:
    body = bytearray()
    while True:
        size = int((await reader.readline()).split(b";")[0], 16)
        if size == 0:
            await reader.readuntil(b"\r\n")
            return bytes(body)
        body.extend(await reader.readexactly(size))
        await reader.readexactly(2)


def token_source(endpoint: Endpoint, tls: ssl.SSLContext | None, time: Time) -> TokenSource:
    """Where the access tokens of a client configured for `endpoint` come from: its projected
    assertion file and one HTTP request per grant, bounded on the client's `time`."""

    async def read_file(path: Path) -> bytes:
        return await asyncio.to_thread(path.read_bytes)

    async def ask(form: TokenForm) -> EndpointAnswer:
        try:
            return await time.timeout(
                waits.TOKEN_REQUEST, TOKEN_REQUEST_TIMEOUT, post_form(endpoint, form, tls=tls)
            )
        except Elapsed:
            raise EndpointUnreachableError(_NOT_ANSWERED_IN_TIME) from None

    return TokenSource(read_file=read_file, ask=ask)
