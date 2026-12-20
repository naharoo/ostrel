"""The responder commands: `serve`, `ready`, `shutdown`, `served`, `release` and `reports`, and the
handlers of the example contract a scenario drives."""

from __future__ import annotations

import asyncio
import contextlib
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any

from opentelemetry import baggage, trace

from conformance_driver.raw import Command, milliseconds, string_of
from conformance_driver.shapes import DriverError, Shape, refusal
from ostrel.responder.cancelled import (
    Cancelled,
    Requested,
    StreamEnded,
)
from ostrel.responder.handled import (
    CancelReported,
    DeclaredReply,
    Handled,
    Response,
    Undeclared,
)
from ostrel.responder.handlers import Handler, Handlers, HandlersError
from ostrel.responder.serve import Serve
from ostrel.responder.serve_error import ServeError
from ostrel.responder.stream import IncomingError, IncomingFault, ItemSendError

if TYPE_CHECKING:
    from ostrel.client import Ostrel
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.details import Identity
    from ostrel.responder.ready import Ready
    from ostrel.responder.stream import RawIncoming, RawSender

RESPONDER_COMMANDS = frozenset({"serve", "ready", "shutdown", "served", "release", "reports"})

CONTENT_HASH = "sha256:" + "0" * 64
DESCRIPTOR_SET = b"conformance"
WATCH = "acme.orders.v1.Feed/Watch"
SYNC = "acme.orders.v1.Feed/Sync"
CHAT = "acme.orders.v1.Feed/Chat"
PANIC_TEXT = "the secret the handler knew"


def _identity(identity: Identity) -> Shape:
    attributes: Shape = {}
    for name, value in identity.attributes or ():
        attributes[name] = _attribute(value)
    return {"id": identity.id, "labels": dict(identity.labels), "attributes": attributes}


def _attribute(value: Any) -> Shape:  # noqa: ANN401
    flag = value.as_bool()
    if flag is not None:
        return {"type": "bool", "value": flag}
    number = value.as_int()
    if number is not None:
        return {"type": "int", "value": str(number)}
    text = value.as_str()
    if text is not None:
        return {"type": "string", "value": text}
    return {"type": "string_list", "value": list(value.as_string_list() or ())}


def _trace_seen() -> Shape:
    context = trace.get_current_span().get_span_context()
    return {
        "trace_id": f"{context.trace_id:032x}" if context.is_valid else None,
        "baggage": {name: str(value) for name, value in baggage.get_all().items()},
    }


def _why(cancelled: Cancelled) -> Shape:
    why: Shape = {"why": cancelled.name}
    if isinstance(cancelled, Requested):
        why["reason"] = cancelled.reason
    if isinstance(cancelled, StreamEnded):
        why["code"] = cancelled.code.name
        why["detail_code"] = cancelled.detail_code
    return why


@dataclass
class Observed:
    """What the handlers saw and the gates they wait at, which the scenarios read and release."""

    reports: list[Shape] = field(default_factory=list)
    released: set[str] = field(default_factory=set)
    changed: asyncio.Condition = field(default_factory=asyncio.Condition)
    _waking: set[asyncio.Task[None]] = field(default_factory=set)

    def report(self, report: Shape) -> None:
        self.reports.append(report)
        self._notify()

    def release(self, gate: str) -> None:
        self.released.add(gate)
        self._notify()

    def _notify(self) -> None:
        waking = asyncio.get_running_loop().create_task(self._wake())
        self._waking.add(waking)
        waking.add_done_callback(self._waking.discard)

    async def _wake(self) -> None:
        async with self.changed:
            self.changed.notify_all()

    async def passed(self, gate: str) -> None:
        async with self.changed:
            await self.changed.wait_for(lambda: gate in self.released)

    async def until_reports(self, count: int) -> list[Shape]:
        async with self.changed:
            await self.changed.wait_for(lambda: len(self.reports) >= count)
            return list(self.reports)

    def stopped(self, ctx: Ctx, cancelled: Cancelled) -> None:
        self.report({"cancelled": {"call_id": ctx.call_id, **_why(cancelled)}})


async def _gate(observed: Observed, ctx: Ctx, name: str) -> Handled:
    """Waits at the gate `name` until it is released or the attempt is stopped."""
    released = asyncio.ensure_future(observed.passed(name))
    stopped = asyncio.ensure_future(ctx.cancelled())
    try:
        await asyncio.wait({released, stopped}, return_when=asyncio.FIRST_COMPLETED)
        if released.done():
            return Response(f"released:{name}".encode())
        observed.stopped(ctx, stopped.result())
        return CancelReported()
    finally:
        for task in (released, stopped):
            task.cancel()
        await asyncio.gather(released, stopped, return_exceptions=True)


def _percent(text: str) -> int | None:
    return int(text) if text.isascii() and text.isdigit() else None


async def _scripted(observed: Observed, ctx: Ctx, request: bytes) -> Handled:
    text = request.decode("utf-8", errors="replace")
    observed.report(
        {
            "started": {
                "call_id": ctx.call_id,
                "attempt": str(ctx.attempt),
                "key": ctx.idempotency_key,
                "request": text,
                "request_type": ctx.request_type,
                "response_type": ctx.response_type,
                "declared_errors": list(ctx.declared_errors),
                "tenant": ctx.tenant,
                "client": _identity(ctx.client),
                "user": None if ctx.user is None else _identity(ctx.user),
                "metadata": dict(ctx.metadata),
                "forwarded_token": None
                if ctx.forwarded_token is None
                else ctx.forwarded_token.expose(),
                "trace": _trace_seen(),
            }
        }
    )
    first, _, rest = text.partition(":")
    if ":" not in text:
        return await _without_arguments(observed, ctx, first, request)
    second, _, third = rest.partition(":")
    if first == "gate":
        return await _gate(observed, ctx, second)
    if first == "reporting" and ":" in rest:
        ctx.progress(_percent(second), "working")
        return await _gate(observed, ctx, third)
    if first == "app_error":
        return DeclaredReply(second, third.encode(), retryable=True)
    if first == "progress":
        ctx.progress(_percent(second), third)
        return Response(b"progressed")
    return Response(request)


async def _without_arguments(observed: Observed, ctx: Ctx, word: str, request: bytes) -> Handled:
    if word == "cancel":
        observed.stopped(ctx, await ctx.cancelled())
        return CancelReported()
    if word == "cancelled_now":
        return CancelReported()
    if word == "fail":
        return Undeclared(PANIC_TEXT)
    if word == "panic":
        raise RuntimeError(PANIC_TEXT)
    return Response(request)


def _incoming_failed(observed: Observed, error: IncomingError) -> None:
    if error.fault is IncomingFault.STOPPED and error.cancelled is not None:
        observed.report({"incoming_stopped": _why(error.cancelled)})
    else:
        observed.report({"incoming_failed": str(error)})


def _watch(observed: Observed) -> Handler:
    async def run(ctx: Ctx, request: bytes, _items: RawIncoming, out: RawSender) -> Handled:
        text = request.decode("utf-8", errors="replace")
        observed.report({"started": {"call_id": ctx.call_id, "request": text}})
        for item in text.split(","):
            if not item:
                continue
            try:
                await out.send(item.encode())
            except ItemSendError as error:
                observed.report({"send_failed": str(error)})
                return CancelReported()
        return Response(b"")

    return Handler.request_stream(WATCH, run)


def _sync(observed: Observed) -> Handler:
    async def run(ctx: Ctx, _request: bytes, items: RawIncoming, _out: RawSender) -> Handled:
        observed.report({"started": {"call_id": ctx.call_id}})
        read: list[str] = []
        while True:
            try:
                item = await items.next()
            except IncomingError as error:
                _incoming_failed(observed, error)
                return CancelReported()
            if item is None:
                break
            read.append(item.decode("utf-8", errors="replace"))
        observed.report({"items": read})
        return Response(",".join(read).encode())

    return Handler.stream_request(SYNC, run)


def _chat(observed: Observed) -> Handler:
    async def run(ctx: Ctx, _request: bytes, items: RawIncoming, out: RawSender) -> Handled:
        observed.report({"started": {"call_id": ctx.call_id}})
        try:
            await out.send(b"hi")
        except ItemSendError as error:
            observed.report({"send_failed": str(error)})
            return CancelReported()
        while True:
            try:
                item = await items.next()
            except IncomingError as error:
                _incoming_failed(observed, error)
                return CancelReported()
            if item is None:
                return Response(b"")

    return Handler.channel(CHAT, run)


def _handlers_of(observed: Observed, ops: list[str]) -> Handlers:
    entries: list[Handler] = []
    streaming = {WATCH: _watch, SYNC: _sync, CHAT: _chat}
    for op in ops:
        if op in streaming:
            entries.append(streaming[op](observed))
            continue

        async def run(ctx: Ctx, request: bytes) -> Handled:
            return await _scripted(observed, ctx, request)

        try:
            entries.append(Handler.unary(op, run))
        except HandlersError as error:
            raise refusal("argument", f"op {op}: {error}") from error
    try:
        return Handlers(content_hash=CONTENT_HASH, descriptor_set=DESCRIPTOR_SET, entries=entries)
    except HandlersError as error:
        raise refusal("handlers", error) from error


async def _until(stop: asyncio.Event) -> None:
    await stop.wait()


def _ops_of(command: Command) -> list[str]:
    ops = command.get("ops")
    if not isinstance(ops, list):
        return []
    return [op for op in ops if isinstance(op, str)]


def _settings(serve: Serve, settings: Command) -> None:
    group = settings.get("group")
    if isinstance(group, str):
        serve.group(group)
    capacity = settings.get("capacity")
    if isinstance(capacity, int) and not isinstance(capacity, bool):
        serve.capacity(capacity)


@dataclass
class Serving:
    ready: Ready | None
    shutdown: asyncio.Event
    ended: asyncio.Task[None]
    answered: bool = False


class Responders:
    """The responders a scenario names, and the commands that use them."""

    def __init__(self) -> None:
        self.observed = Observed()
        self._serving: dict[str, Serving] = {}

    async def run(self, ostrel: Ostrel | None, name: str, command: Command) -> Shape:
        if name == "serve":
            if ostrel is None:
                raise refusal("not_connected", "no `connect` command ran")
            return self._serve(ostrel, command)
        if name == "release":
            self.observed.release(string_of(command, "gate"))
            return {"released": True}
        if name == "reports":
            count = command.get("count", 1)
            reports = await self.observed.until_reports(count if isinstance(count, int) else 1)
            return {"reports": reports}
        serving = self._serving.get(string_of(command, "serve"))
        if serving is None:
            raise refusal("argument", "no such responder")
        if name == "ready":
            return await self._ready(serving)
        return await self._ended(serving, shutdown=name == "shutdown")

    def _serve(self, ostrel: Ostrel, command: Command) -> Shape:
        name = string_of(command, "as")
        serve = Serve(ostrel._gateway, _handlers_of(self.observed, _ops_of(command)))
        _settings(serve, command)
        timeout = milliseconds(command, "drain_timeout_ms")
        if timeout is not None:
            serve.drain_timeout(timeout)
        labels = command.get("labels")
        if isinstance(labels, dict):
            for label, value in labels.items():
                serve.label(label, value if isinstance(value, str) else "")
        for also in command.get("and") or []:
            serve.and_serve(_handlers_of(self.observed, _ops_of(also)))
            _settings(serve, also)
        ready = serve.ready()
        stop = asyncio.Event()
        ended = asyncio.ensure_future(serve.run_until(_until(stop)))
        self._serving[name] = Serving(ready, stop, ended)
        return {"serving": True}

    async def _ready(self, serving: Serving) -> Shape:
        ready, serving.ready = serving.ready, None
        if ready is None:
            raise refusal("argument", "no such responder, or ready was asked already")
        try:
            await ready.wait()
        except ServeError as error:
            raise refusal("serve", error) from error
        return {"ready": True}

    async def _ended(self, serving: Serving, *, shutdown: bool) -> Shape:
        if shutdown:
            serving.shutdown.set()
        if serving.answered:
            raise refusal("argument", "the responder ended already")
        serving.answered = True
        try:
            await serving.ended
        except ServeError as error:
            raise refusal("serve", error) from error
        except Exception as error:
            raise refusal("serve", repr(error)) from error
        return {"ended": True}

    async def close(self) -> None:
        for serving in self._serving.values():
            serving.shutdown.set()
            serving.ended.cancel()
            with contextlib.suppress(BaseException):
                await serving.ended


__all__ = ["RESPONDER_COMMANDS", "DriverError", "Responders"]
