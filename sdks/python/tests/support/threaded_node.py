"""A fake gateway and token endpoint on an event loop of their own, in a thread, so that a test with
no event loop of its own can use the blocking sdk against it. A scenario is a coroutine that runs on
the node's loop while the test thread blocks in the sdk."""

from __future__ import annotations

import asyncio
import contextlib
import json
import threading
from typing import TYPE_CHECKING, Any, Self

import ostrel
from support.gateway import GatewayNode
from support.http1 import HttpPeer
from support.peer import ScriptedPeer

if TYPE_CHECKING:
    import concurrent.futures
    from collections.abc import Awaitable, Callable
    from types import TracebackType

SCENARIO_GRACE = 20.0


class ThreadedNode:
    def __init__(self) -> None:
        self._loop = asyncio.new_event_loop()
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._stack = contextlib.AsyncExitStack()
        self.peer: ScriptedPeer
        self.tokens: HttpPeer
        self.node: GatewayNode | None = None
        self.token_requests = 0
        self.refuse_tokens = False
        self._granting: asyncio.Future[None]

    def _serve(self) -> None:
        asyncio.set_event_loop(self._loop)
        self._loop.run_forever()

    def on_loop(self, coroutine: Awaitable[Any]) -> concurrent.futures.Future[Any]:
        async def run() -> Any:  # noqa: ANN401
            return await coroutine

        return asyncio.run_coroutine_threadsafe(run(), self._loop)

    async def _open(self) -> None:
        self.peer = await self._stack.enter_async_context(ScriptedPeer.listen())
        self.tokens = await self._stack.enter_async_context(HttpPeer.listen())
        self._granting = asyncio.ensure_future(self._grant_tokens())

    async def _grant_tokens(self) -> None:
        while True:
            request = await self.tokens.request()
            self.token_requests += 1
            if self.refuse_tokens:
                request.answer(401, b'{"error":"invalid_client"}', reason="Unauthorized")
                continue
            body = json.dumps({"access_token": "tok", "expires_in": 900}).encode()
            request.answer(200, body)

    def __enter__(self) -> Self:
        self._thread.start()
        self.on_loop(self._open()).result(SCENARIO_GRACE)
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        self.on_loop(self._close()).result(SCENARIO_GRACE)
        self._loop.call_soon_threadsafe(self._loop.stop)
        self._thread.join()
        self._loop.close()

    async def _close(self) -> None:
        self._granting.cancel()
        await asyncio.gather(self._granting, return_exceptions=True)
        await self._stack.aclose()
        current = asyncio.current_task()
        rest = [task for task in asyncio.all_tasks() if task is not current]
        for task in rest:
            task.cancel()
        await asyncio.gather(*rest, return_exceptions=True)

    def config(self) -> ostrel.Config:
        credentials = ostrel.ClientSecretCredentials(
            ostrel.ClientId.parse("billing"), ostrel.ClientSecret("s3cr3t")
        )
        endpoint = ostrel.Endpoint.parse(
            f"http://{self.peer.listening.host}:{self.peer.listening.port}"
        )
        tokens = ostrel.Endpoint.parse(f"http://127.0.0.1:{self.tokens.port}/oauth2/token")
        return ostrel.Config.new(endpoint, credentials).with_token_endpoint(tokens)

    def play(
        self, scenario: Callable[[GatewayNode], Awaitable[Any]]
    ) -> concurrent.futures.Future[Any]:
        """Starts `scenario` on the node's loop with the gateway side of the client's connection."""

        async def scene() -> Any:  # noqa: ANN401
            if self.node is None:
                self.node = GatewayNode(await self.peer.connection())
            return await scenario(self.node)

        return self.on_loop(scene())
