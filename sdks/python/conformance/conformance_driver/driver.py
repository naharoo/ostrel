"""The driver: the commands of the vocabulary, run with the public API of the SDK."""

from __future__ import annotations

import os
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING, Any

from conformance_driver.calls import Calls
from conformance_driver.clock import ManualClock
from conformance_driver.raw import Command, milliseconds, string_of
from conformance_driver.shapes import DriverError, Shape, refusal
from ostrel import Ostrel
from ostrel.backoff import ReconnectBackoff
from ostrel.config import (
    ClientId,
    Config,
    ConfigError,
    Endpoint,
    EndpointError,
    FederationCredentials,
)

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable


class Driver:
    """What a scenario drives: one client on a manual clock, and what it started."""

    def __init__(self) -> None:
        self.clock = ManualClock()
        self.draw = 0.0
        self._ostrel: Ostrel | None = None
        self._assertion: Path | None = None
        self._calls = Calls(self.clock)

    def close(self) -> None:
        if self._assertion is not None:
            self._assertion.unlink(missing_ok=True)

    def ostrel(self) -> Ostrel:
        if self._ostrel is None:
            raise refusal("not_connected", "no `connect` command ran")
        return self._ostrel

    async def run(self, name: str, command: Command) -> Shape:
        trace = command.get("trace")
        if trace is None:
            return await self._dispatch(name, command)
        return await self._in_trace(trace, lambda: self._dispatch(name, command))

    async def _in_trace(self, trace: Any, run: Callable[[], Awaitable[Shape]]) -> Shape:  # noqa: ANN401, ARG002
        return await run()

    async def _dispatch(self, name: str, command: Command) -> Shape:
        match name:
            case "connect":
                return await self._connect(command)
            case "advance":
                by = milliseconds(command, "ms")
                if by is None:
                    raise refusal("argument", "`ms` is required")
                await self.clock.advance(by)
                return {"now_ms": self.clock.elapsed_ms()}
            case "asleep":
                wait = string_of(command, "wait")
                count = command.get("count", 1)
                await self.clock.settled(wait, count)
                return {"asleep": self.clock.asleep(wait), "ended": self.clock.ended(wait)}
            case "waits":
                return self.clock.waits()
            case "jitter":
                draw = command.get("draw")
                if isinstance(draw, bool) or not isinstance(draw, int | float) or not 0 <= draw < 1:
                    raise refusal("argument", "`draw` is a number in [0, 1)")
                self.draw = float(draw)
                return {"draw": draw}
            case (
                "call"
                | "start"
                | "attach"
                | "result"
                | "cancel"
                | "detach"
                | "cancel_call"
                | "cancel_by_key"
                | "status"
                | "start_broadcast"
                | "attach_broadcast"
                | "next_branch"
                | "collect_broadcast"
            ):
                return await self._calls.run(self.ostrel(), name, command)
        raise refusal("unknown_command", name)

    async def _connect(self, command: Command) -> Shape:
        try:
            config = self._config_of(command)
        except ConfigError as error:
            raise refusal("config", error) from error
        except (EndpointError, KeyError, OSError) as error:
            raise refusal("connect", error) from error

        def drawn(window: float) -> float:
            return window * self.draw

        try:
            self._ostrel = await Ostrel.connect(
                config, time=self.clock.time(), backoff=ReconnectBackoff(drawn)
            )
        except Exception as error:
            raise refusal("connect", error) from error
        return {"connected": True}

    def _config_of(self, command: Command) -> Config:
        assertion = command.get("assertion")
        if not isinstance(assertion, str):
            return Config.from_env()
        file = Path(tempfile.gettempdir()) / f"ostrel-conformance-{os.getpid()}"
        file.write_text(assertion, encoding="utf-8")
        self._assertion = file
        client_id = command.get("client_id")
        credentials = FederationCredentials(
            file, ClientId.parse(client_id) if isinstance(client_id, str) else None
        )
        return Config.new(
            Endpoint.parse(os.environ["OSTREL_ENDPOINT"]), credentials
        ).with_token_endpoint(Endpoint.parse(os.environ["OSTREL_TOKEN_ENDPOINT"]))


__all__ = ["Driver", "DriverError"]
