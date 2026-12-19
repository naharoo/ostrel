"""A client over a scripted gateway, with the clock and the tokens a test moves."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

from ostrel.client import Ostrel

from ostrel.backoff import ReconnectBackoff
from ostrel.bounds import Bounds
from ostrel.gateway_rpcs import Gateway
from ostrel.pool import Pool
from ostrel.timing import Time
from ostrel.transport import Target
from support.aio import bounded
from support.gateway import GatewayNode
from support.manual_time import ManualTime
from support.tokens import IssuedTokens

if TYPE_CHECKING:
    from support.peer import ScriptedPeer


class Wired:
    """A gateway client over a scripted peer, with the clock and the tokens a test moves."""

    def __init__(self, peer: ScriptedPeer, *, bounds: Bounds | None = None) -> None:
        self.peer = peer
        self.clock = ManualTime()
        self.time = Time(self.clock)
        self.issued = IssuedTokens()
        self.dials = 0
        self.started = asyncio.Event()
        self.fail_dials: list[OSError] = []
        self.hold_dial: asyncio.Event | None = None
        target = Target(peer.listening.host, peer.listening.port)
        self.pool = Pool(target, time=self.time, opener=self._open)
        self.tokens = self.issued.tokens(self.time)
        self.gateway = Gateway(
            self.pool,
            self.tokens,
            self.time,
            bounds or Bounds(),
            ReconnectBackoff(lambda window: window),
        )

    async def _open(self, target: Target) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
        self.dials += 1
        self.started.set()
        if self.hold_dial is not None:
            await self.hold_dial.wait()
        if self.fail_dials:
            raise self.fail_dials.pop(0)
        return await asyncio.open_connection(target.host, target.port)

    async def node(self) -> GatewayNode:
        return GatewayNode(await bounded("a connection", self.peer.connection()))

    def ostrel(self) -> Ostrel:
        return Ostrel(self.gateway)
