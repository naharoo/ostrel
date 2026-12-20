"""A blocking face of the client and the responder, for programs that have no event loop.

Every operation runs the asynchronous sdk on one private event loop that lives in a thread of
its own, and waits for it: nothing of the protocol is done here, so a result, a stream or an
exception is the one the asynchronous sdk gives, unchanged. Handlers a responder serves stay
coroutine functions and run on the private loop, as do the callbacks given to a blocking method.

Any thread may use a client; one stream, handle or branch iterator is for one thread at a time,
as it is for one task in the asynchronous sdk.
"""

from __future__ import annotations

import asyncio
import concurrent.futures
import functools
import inspect
import threading
from typing import TYPE_CHECKING, Any, Generic, TypeVar, Unpack, cast

from ostrel.client import Attachment
from ostrel.client import Ostrel as AsyncOstrel
from ostrel.handle import Branches, CallHandle
from ostrel.responder.ready import Ready
from ostrel.responder.serve import Serve as AsyncServe
from ostrel.streaming import BidiStream, ClientStream, ServerStream

if TYPE_CHECKING:
    from collections.abc import Callable, Coroutine
    from types import TracebackType

    from google.protobuf.message import Message

    from ostrel.backoff import ReconnectBackoff
    from ostrel.call import CallOptions
    from ostrel.config import Config
    from ostrel.handle import Collected
    from ostrel.ops import Op
    from ostrel.responder.handlers import Handlers
    from ostrel.snapshot import CallSnapshot
    from ostrel.timing import Time

T = TypeVar("T")
Req = TypeVar("Req", bound="Message")
Resp = TypeVar("Resp", bound="Message")
Stub = TypeVar("Stub")


class InsideEventLoopError(RuntimeError):
    """A blocking method was called from a thread that runs an event loop, where waiting would
    stop that loop; the asynchronous `ostrel.Ostrel` is for there."""

    def __init__(self) -> None:
        super().__init__(
            "a blocking ostrel.sync method was called from a running event loop; "
            "use the asynchronous ostrel.Ostrel there"
        )


class ClosedError(RuntimeError):
    """The client was closed: nothing more can be asked of it and what it was doing is cancelled."""

    def __init__(self) -> None:
        super().__init__("the ostrel.sync client is closed")


class _NotSupportedError(TypeError):
    def __init__(self, target: object, what: str) -> None:
        super().__init__(f"{type(target).__name__} {what}")


class _Running(Generic[T]):
    """One coroutine on the private loop, and the means to wait for it or cancel it."""

    def __init__(self, loop: asyncio.AbstractEventLoop, coroutine: Coroutine[Any, Any, T]) -> None:
        self._loop = loop
        self._coroutine = coroutine
        self._task: asyncio.Task[T]
        self._outcome: concurrent.futures.Future[T] = concurrent.futures.Future()
        loop.call_soon_threadsafe(self._start)

    def _start(self) -> None:
        self._task = self._loop.create_task(self._coroutine)
        self._task.add_done_callback(self._finished)

    def _finished(self, task: asyncio.Task[T]) -> None:
        if task.cancelled():
            self._outcome.set_exception(concurrent.futures.CancelledError())
        elif (error := task.exception()) is not None:
            self._outcome.set_exception(error)
        else:
            self._outcome.set_result(task.result())

    def cancel(self) -> None:
        self._loop.call_soon_threadsafe(self._cancel_task)

    def _cancel_task(self) -> None:
        self._task.cancel()

    def wait(self, graceful: Callable[[], None] | None) -> T:
        """The result. An interrupt of the waiting thread asks the coroutine to end, by `graceful`
        where there is one and by cancelling it otherwise, waits until it has, and is raised."""
        try:
            return self._outcome.result()
        except KeyboardInterrupt:
            if graceful is None:
                self.cancel()
            else:
                graceful()
            concurrent.futures.wait([self._outcome])
            raise


def _forbid_a_running_loop() -> None:
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return
    raise InsideEventLoopError


def _refuse_inside_a_loop(coroutine: Coroutine[Any, Any, Any]) -> None:
    try:
        _forbid_a_running_loop()
    except InsideEventLoopError:
        coroutine.close()
        raise


class _Loop:
    """The private event loop and its thread."""

    def __init__(self) -> None:
        self._loop = asyncio.new_event_loop()
        self._lock = threading.Lock()
        self._closing = False
        self._thread = threading.Thread(target=self._serve, name="ostrel-sync", daemon=True)
        self._thread.start()

    def _serve(self) -> None:
        asyncio.set_event_loop(self._loop)
        try:
            self._loop.run_forever()
        finally:
            self._loop.close()

    def _admit(self, coroutine: Coroutine[Any, Any, T], *, internal: bool) -> _Running[T]:
        _refuse_inside_a_loop(coroutine)
        with self._lock:
            if self._closing and not internal:
                coroutine.close()
                raise ClosedError
            return _Running(self._loop, coroutine)

    def run(
        self, coroutine: Coroutine[Any, Any, T], *, graceful: Callable[[], None] | None = None
    ) -> T:
        running = self._admit(coroutine, internal=False)
        try:
            return running.wait(graceful)
        except concurrent.futures.CancelledError:
            raise ClosedError from None

    def signal(self, action: Callable[[], None]) -> None:
        """Runs `action` on the loop, once, without waiting for it."""
        with self._lock:
            if self._closing:
                raise ClosedError
            self._loop.call_soon_threadsafe(action)

    def close(self, finishing: Coroutine[Any, Any, None]) -> None:
        """Cancels whatever is running, so that what waits on it raises `ClosedError`, runs
        `finishing`, and joins the thread. A second close waits for the first and does nothing."""
        _refuse_inside_a_loop(finishing)
        with self._lock:
            first = not self._closing
            self._closing = True
        if not first:
            finishing.close()
            self._thread.join()
            return
        try:
            self._admit(self._cancel_the_rest(), internal=True).wait(None)
            self._admit(finishing, internal=True).wait(None)
        finally:
            self._loop.call_soon_threadsafe(self._loop.stop)
            self._thread.join()

    async def _cancel_the_rest(self) -> None:
        current = asyncio.current_task()
        rest = [task for task in asyncio.all_tasks() if task is not current]
        for task in rest:
            task.cancel()
        await asyncio.gather(*rest, return_exceptions=True)
        await self._loop.shutdown_asyncgens()


_BRIDGED = (CallHandle, Branches, Attachment, ServerStream, ClientStream, BidiStream, Ready)


def _wrapped(loop: _Loop, value: object) -> Any:  # noqa: ANN401
    if isinstance(value, _BRIDGED):
        return _Bridge(loop, value)
    return value


class _Bridge(Generic[T]):
    """An object of the asynchronous sdk whose coroutines block, whose iteration and `with` are
    synchronous, and whose results that are such objects are bridged in turn."""

    def __init__(self, loop: _Loop, target: T) -> None:
        self._loop = loop
        self._target = target

    def __getattr__(self, name: str) -> Any:  # noqa: ANN401
        if name.startswith("_"):
            raise AttributeError(name)
        value = getattr(self._target, name)
        if callable(value):
            return functools.partial(self._call, value)
        return _wrapped(self._loop, value)

    def _call(self, function: Callable[..., Any], *args: Any, **kwargs: Any) -> Any:  # noqa: ANN401
        async def invoke() -> Any:  # noqa: ANN401
            result = function(*args, **kwargs)
            if inspect.isawaitable(result):
                return await result
            return result

        result = self._loop.run(invoke())
        return self if result is self._target else _wrapped(self._loop, result)

    def _awaited(self, method: str, *args: object) -> Any:  # noqa: ANN401
        function = getattr(self._target, method, None)
        if function is None:
            raise _NotSupportedError(self._target, f"does not support {method}")
        return self._call(function, *args)

    def __iter__(self) -> _Bridge[T]:
        if not hasattr(self._target, "__aiter__"):
            raise _NotSupportedError(self._target, "is not iterable")
        return self

    def __next__(self) -> Any:  # noqa: ANN401
        try:
            return self._awaited("__anext__")
        except StopAsyncIteration:
            raise StopIteration from None

    def __enter__(self) -> _Bridge[T]:
        self._awaited("__aenter__")
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> bool:
        return bool(self._awaited("__aexit__", kind, error, trace))


class Serve(_Bridge[AsyncServe]):
    """A responder that serves until it is stopped. `run` blocks; `stop` is for another thread, or a
    handler, and drains the responder as the asynchronous `run_until` does. An interrupt of the
    thread that runs it stops it the same way before it is raised."""

    def __init__(self, loop: _Loop, target: AsyncServe) -> None:
        super().__init__(loop, target)
        self._stopped = asyncio.Event()

    def run(self) -> None:
        self._loop.run(self._serving(), graceful=self.stop)

    async def _serving(self) -> None:
        await self._target.run_until(self._until_stopped())

    async def _until_stopped(self) -> None:
        await self._stopped.wait()

    def stop(self) -> None:
        self._loop.signal(self._stopped.set)


class Ostrel:
    """The client a caller reaches Ostrel through, with blocking methods. Close it, or use it in a
    `with` block: closing waits for the loop thread to end, and what was still running is cancelled
    and raises `ClosedError` where it is waited on."""

    def __init__(self, client: AsyncOstrel, loop: _Loop) -> None:
        self._client = client
        self._loop = loop

    @classmethod
    def connect(
        cls,
        config: Config,
        *,
        time: Time | None = None,
        backoff: ReconnectBackoff | None = None,
    ) -> Ostrel:
        """A client over `config`, holding its first access token; the errors are those of
        `ostrel.Ostrel.connect`."""
        _forbid_a_running_loop()
        loop = _Loop()
        try:
            client = loop.run(AsyncOstrel.connect(config, time=time, backoff=backoff))
        except BaseException:
            loop.close(_nothing())
            raise
        return cls(client, loop)

    def close(self) -> None:
        self._loop.close(self._client.aclose())

    def __enter__(self) -> Ostrel:
        return self

    def __exit__(self, *_exit: object) -> None:
        self.close()

    def client(self, stub: Callable[[AsyncOstrel], Stub]) -> Stub:
        """A stub client class of a generated module, made over this client: its coroutine methods
        block, and the streams and handles it returns are bridged as the client's own are."""
        return _Bridge(self._loop, stub(self._client))  # type: ignore[return-value]

    def call(self, op: Op[Req, Resp, Any], request: Req, **options: Unpack[CallOptions]) -> Resp:
        return self._loop.run(self._client.call(op, request, **options))

    def start(
        self, op: Op[Req, Resp, Any], request: Req, **options: Unpack[CallOptions]
    ) -> _Bridge[CallHandle[Resp]]:
        return _Bridge(self._loop, self._loop.run(self._client.start(op, request, **options)))

    def branches(
        self, op: Op[Req, Resp, Any], request: Req, **options: Unpack[CallOptions]
    ) -> _Bridge[Branches[Resp]]:
        return _Bridge(self._loop, self._loop.run(self._client.branches(op, request, **options)))

    def collect(
        self, op: Op[Req, Resp, Any], request: Req, **options: Unpack[CallOptions]
    ) -> Collected[Resp]:
        return self._loop.run(self._client.collect(op, request, **options))

    def attach(
        self,
        op: Op[Any, Resp, Any],
        id_of_call: str,
        *,
        expecting: bool = True,
        **options: Unpack[CallOptions],
    ) -> _Bridge[Attachment[Resp]]:
        attached = self._client.attach(op, id_of_call, expecting=expecting, **options)
        return _Bridge(self._loop, self._loop.run(attached))

    def attach_branches(
        self,
        op: Op[Any, Resp, Any],
        id_of_call: str,
        *,
        expecting: bool = True,
        **options: Unpack[CallOptions],
    ) -> _Bridge[Branches[Resp]] | Collected[Resp]:
        attached = self._loop.run(
            self._client.attach_branches(op, id_of_call, expecting=expecting, **options)
        )
        return _wrapped(self._loop, attached)  # type: ignore[no-any-return]

    def cancel(self, id_of_call: str, reason: str = "") -> CallSnapshot:
        return self._loop.run(self._client.cancel(id_of_call, reason))

    def cancel_by_key(self, op: Op[Any, Any, Any], key: str, reason: str = "") -> CallSnapshot:
        return self._loop.run(self._client.cancel_by_key(op, key, reason))

    def call_status(self, id_of_call: str, *, include_result: bool = False) -> CallSnapshot:
        return self._loop.run(self._client.call_status(id_of_call, include_result=include_result))

    def request_stream(
        self, op: Op[Req, Resp, Any], request: Req, **options: Unpack[CallOptions]
    ) -> _Bridge[ServerStream[Resp]]:
        return cast(
            "_Bridge[ServerStream[Resp]]",
            self._on_the_loop(self._client.request_stream, op, request, **options),
        )

    def stream_request(
        self,
        op: Op[Req, Resp, Any],
        **options: Any,  # noqa: ANN401
    ) -> _Bridge[ClientStream[Req, Resp]]:
        return cast(
            "_Bridge[ClientStream[Req, Resp]]",
            self._on_the_loop(self._client.stream_request, op, **options),
        )

    def channel(
        self,
        op: Op[Req, Resp, Any],
        **options: Any,  # noqa: ANN401
    ) -> _Bridge[BidiStream[Req, Resp]]:
        return cast(
            "_Bridge[BidiStream[Req, Resp]]", self._on_the_loop(self._client.channel, op, **options)
        )

    def serve(self, handlers: Handlers) -> Serve:
        """A responder of `handlers`, built as `ostrel.Ostrel.serve` does and run by `Serve.run`."""
        return Serve(self._loop, self._client.serve(handlers))

    def _on_the_loop(
        self,
        make: Callable[..., Any],
        *args: Any,  # noqa: ANN401
        **kwargs: Any,  # noqa: ANN401
    ) -> Any:  # noqa: ANN401
        async def made() -> Any:  # noqa: ANN401
            return make(*args, **kwargs)

        return _Bridge(self._loop, self._loop.run(made()))


async def _nothing() -> None:
    return None
