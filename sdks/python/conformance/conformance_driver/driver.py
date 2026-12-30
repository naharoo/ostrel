"""The driver: the commands of the vocabulary, run with the public API of the SDK."""

from __future__ import annotations

import logging
import os
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING, Any

from opentelemetry import context as otel_context
from opentelemetry.baggage.propagation import W3CBaggagePropagator
from opentelemetry.trace.propagation.tracecontext import TraceContextTextMapPropagator

from conformance_driver.calls import Calls
from conformance_driver.clock import ManualClock
from conformance_driver.deprecation import DeprecationWarnings
from conformance_driver.raw import Command, string_of, whole_milliseconds
from conformance_driver.serving import RESPONDER_COMMANDS, Responders
from conformance_driver.shapes import DriverError, Shape, refusal
from conformance_driver.streams import Streams
from conformance_driver.vocabulary import unknown_argument
from ostrel import (
    ClientId,
    Config,
    ConfigError,
    Endpoint,
    EndpointError,
    FederationCredentials,
    Ostrel,
    ReconnectBackoff,
)

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable


_CALL_COMMANDS = frozenset(
    {
        "call",
        "start",
        "attach",
        "result",
        "cancel",
        "detach",
        "cancel_call",
        "cancel_by_key",
        "status",
        "start_broadcast",
        "attach_broadcast",
        "next_branch",
        "collect_broadcast",
    }
)
_CLOCK_COMMANDS = frozenset({"advance", "asleep", "waits", "jitter"})
_STREAM_COMMANDS = frozenset(
    {
        "open_stream",
        "send_item",
        "close_sender",
        "drop_sender",
        "next_item",
        "stream_response",
        "cancel_stream",
    }
)
COMMANDS = (
    frozenset({"connect"})
    | _CLOCK_COMMANDS
    | _CALL_COMMANDS
    | _STREAM_COMMANDS
    | RESPONDER_COMMANDS
    | {"warned"}
)
"""Every command this driver answers; `quit` is the reader's, not the driver's."""


class Driver:
    """What a scenario drives: one client on a manual clock, and what it started."""

    def __init__(self) -> None:
        self.clock = ManualClock()
        self.draw = 0.0
        self._ostrel: Ostrel | None = None
        self._assertion: Path | None = None
        self._calls = Calls(self.clock)
        self._streams = Streams()
        self._responders = Responders()
        self._deprecation = DeprecationWarnings()
        logging.getLogger("ostrel").addHandler(self._deprecation)

    async def close(self) -> None:
        logging.getLogger("ostrel").removeHandler(self._deprecation)
        await self._responders.close()
        if self._assertion is not None:
            self._assertion.unlink(missing_ok=True)

    def ostrel(self) -> Ostrel:
        if self._ostrel is None:
            raise refusal("not_connected", "no `connect` command ran")
        return self._ostrel

    async def run(self, name: str, command: Command) -> Shape:
        unknown = unknown_argument(name, command)
        if unknown is not None:
            raise refusal("argument", unknown)
        trace = command.get("trace")
        if trace is None:
            return await self._dispatch(name, command)
        return await self._in_trace(trace, lambda: self._dispatch(name, command))

    async def _in_trace(self, trace: Any, run: Callable[[], Awaitable[Shape]]) -> Shape:  # noqa: ANN401
        """Runs the command as an application does that is inside a remote span and carries
        baggage, entering both through the propagators of OpenTelemetry."""
        if not isinstance(trace, dict):
            raise refusal("argument", "`trace` is an object")
        carrier = {
            name: value
            for name in ("traceparent", "tracestate", "baggage")
            if isinstance(value := trace.get(name), str)
        }
        context = TraceContextTextMapPropagator().extract(carrier)
        context = W3CBaggagePropagator().extract(carrier, context)
        token = otel_context.attach(context)
        try:
            return await run()
        finally:
            otel_context.detach(token)

    async def _dispatch(self, name: str, command: Command) -> Shape:
        if name == "connect":
            return await self._connect(command)
        if name in _CLOCK_COMMANDS:
            return await self._timing(name, command)
        if name in _CALL_COMMANDS:
            return await self._calls.run(self.ostrel(), name, command)
        if name in _STREAM_COMMANDS:
            return await self._streams.run(self.ostrel(), name, command)
        if name in RESPONDER_COMMANDS:
            return await self._responders.run(self._ostrel, name, command)
        if name == "warned":
            return {"deprecated": self._deprecation.count}
        raise refusal("unknown_command", name)

    async def _settle(self, wait: str, command: Command) -> None:
        """Waits for what `command` asks of `wait`: timers asleep now, or timers that have begun.

        `count` reads the present and `began` reads what has happened, so they are alternatives
        rather than two bounds of one wait; asking for both names no single moment to wait for.
        """
        if "began" not in command:
            await self.clock.settled(wait, command.get("count", 1))
            return
        if "count" in command:
            raise refusal("argument", "`count` and `began` are alternatives")
        begun = command["began"]
        if isinstance(begun, bool) or not isinstance(begun, int) or begun < 1:
            raise refusal("argument", "`began` is a positive whole number")
        await self.clock.begun(wait, begun)

    async def _timing(self, name: str, command: Command) -> Shape:
        if name == "advance":
            by = whole_milliseconds(command, "ms")
            if by is None:
                raise refusal("argument", "`ms` is required")
            await self.clock.advance(by)
            return {"now_ms": self.clock.elapsed_ms()}
        if name == "asleep":
            wait = string_of(command, "wait")
            await self._settle(wait, command)
            return {"asleep": self.clock.asleep(wait), "ended": self.clock.ended(wait)}
        if name == "waits":
            return self.clock.waits()
        draw = command.get("draw")
        if isinstance(draw, bool) or not isinstance(draw, int | float) or not 0 <= draw < 1:
            raise refusal("argument", "`draw` is a number in [0, 1)")
        self.draw = float(draw)
        return {"draw": draw}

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
