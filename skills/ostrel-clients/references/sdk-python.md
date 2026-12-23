# Python SDK

Python 3.11 or later; an asyncio API, async iterators for streams, declared errors as exception subclasses, and a thin blocking wrapper (`ostrel.sync`). PyPI package `ostrel`; the test kit is its `testkit` extra. The four SDK references are parallel: install, connect, call, serve, test. The README of the package is thin: the generated stub and the type hints (`py.typed`) are the best documentation of your contract's exact types. For the normative shape fetch `docs/spec/30-sdks-codegen.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [Install](#install)
- [Connect and configuration](#connect-and-configuration)
- [Calling ops](#calling-ops)
- [Serving ops](#serving-ops)
- [Testing](#testing)
- [Notes](#notes)

## Install

```sh
pip install ostrel                 # runtime; depends on protobuf>=5.28.3,<8
pip install "ostrel[testkit]"      # adds the test kit (testcontainers)
```

Generate messages and type stubs with `protoc --python_out --pyi_out` and the Ostrel stubs with `--ostrel_out=lang=python` (`references/codegen.md`); the stub `orders_ostrel.py` sits beside `orders_pb2.py` and imports it (`python_package` prefixes the `_pb2` module path where your layout needs it). A stub generated for another runtime range fails when it is imported.

## Connect and configuration

```python
import ostrel
from acme.orders.v1 import orders_ostrel as orders_stub, orders_pb2

config = ostrel.Config.from_env()                   # OSTREL_ENDPOINT + credentials
async with await ostrel.Ostrel.connect(config) as client:   # fetches the first token; aclose() on exit
    orders = orders_stub.OrdersClient(client)
```

`Settings(...).resolve(environment)` builds a `Config` in code (programmatic values win over the environment); `Ostrel.connect(config)` is a coroutine. Tokens refresh automatically.

| Variable | Meaning | Default |
|---|---|---|
| `OSTREL_ENDPOINT` | gRPC listener, e.g. `http://ostrel.ostrel.svc:7700` | required |
| `OSTREL_TOKEN_ENDPOINT` | token endpoint | `<endpoint>/oauth2/token` |
| `OSTREL_AUTH` | `federation`, `client_secret`, `private_key_jwt` | `federation` if the assertion file exists, else error |
| `OSTREL_CLIENT_ASSERTION_FILE` | projected service-account token | `/var/run/secrets/ostrel/token` |
| `OSTREL_CLIENT_ID` / `OSTREL_CLIENT_SECRET` | client id; secret for `client_secret` | id optional for federation |
| `OSTREL_PRIVATE_KEY` or `OSTREL_PRIVATE_KEY_FILE`, `OSTREL_KEY_ID` | private JWK, or file holding it | for `private_key_jwt` (also needs the client id) |
| `OSTREL_TLS_CA_FILE` | CA bundle for a TLS endpoint | system roots; plaintext inside a mesh |

Never write a secret value into code or your answer; reference the variable.

## Calling ops

Call options are keyword arguments: `on_behalf_of`, `timeout` (a float, in seconds; tighten only), `metadata`, `target_group` (only on a `TARGETED` op), `idempotency_key` (only meaningful on a `key_header` op; on a `key_field` op the key is read from the request and a passed key is ignored), `on_progress`.

```python
request = orders_pb2.CreateOrderRequest(order_id="o-42", sku="sku-1", quantity=1)
try:
    response = await orders.create(request, timeout=10.0, on_behalf_of=user_jwt)
except orders_stub.OrdersCreateInsufficientStock as declared:       # a declared error is an exception subclass
    print(declared.payload.sku, declared.message, declared.retryable, declared.executed)
except orders_stub.OrdersCreateOrderAlreadyExists:
    ...
except ostrel.CallFailed as failed:                                  # an Ostrel failure with no declared error
    print(failed.code, failed.reject_reason, failed.executed, failed.detail, failed.attempts)
```

A declared error's class is named `<Service><Op><ErrorMessage>` and derives from the op's `<Service><Op>Error` base (`ostrel.DeclaredError`), so you can catch the base. `failed.executed` is `ostrel.Executed.YES`, `NO` or `UNKNOWN`: whether repeating is safe. A `key_field` op's stub refuses locally (`REJECTED` / `INVALID_ARGUMENT`, executed `NO`) a request whose key field is empty.

Long calls: `handle = await orders.start_create(request, **options)` (`handle.call_id`, a result coroutine, `cancel(reason)`, `detach()`; see the generated handle types), and `await orders.attach_create(call_id)` returns an `Attachment` (`await attachment.result(on_progress=...)` once running). `client.cancel(call_id, reason)`, `client.cancel_by_key(...)` and `client.call_status(call_id, include_result=False)` are untyped. Progress: `on_progress=lambda report: ...`.

Broadcast ops: `branches = await notices.announce_branches(request)` (iterate branches as they end) and `collected = await notices.announce_collect(request)` (the decided call and its branches). Streams (never retried or recovered: `STREAM_INTERRUPTED`):

```python
async for event in feed.watch(request):              # request-stream: a ServerStream, an async iterator
    ...
upload = feed.sync(first=None, timeout=60.0)         # stream-request: ClientStream; send awaits credit, then close and read the response
talk = feed.chat()                                   # channel: BidiStream
```

Stream objects are async context managers and have `cancel(reason)` / `aclose()`; use the generated signatures for item send and response methods.

**Blocking code**: `ostrel.sync` runs the asynchronous SDK on a private event loop in a thread, with `Ostrel.connect(...)` and `Serve` as blocking wrappers. Use it only where there is no event loop; calling it from inside a running loop raises `InsideEventLoopError`.

## Serving ops

Subclass the generated abstract `OrdersHandler` (every op is an `async def`) and serve it:

```python
class MyOrders(orders_stub.OrdersHandler):
    async def create(self, ctx: ostrel.Ctx, request: orders_pb2.CreateOrderRequest) -> orders_pb2.CreateOrderResponse:
        if await store.exists(request.order_id):
            raise orders_stub.OrdersCreateOrderAlreadyExists(
                orders_pb2.OrderAlreadyExists(order_id=request.order_id), message="duplicate", retryable=False)
        return orders_pb2.CreateOrderResponse(order_id=await store.insert(request))

    async def export(self, ctx, request):
        chunks = await store.chunks(request)
        for done, chunk in enumerate(chunks):
            if ctx.is_cancelled():
                raise ctx.cancelled_error()
            await store.export(chunk)
            ctx.progress(done * 100 // len(chunks), "exporting")       # counts for progress_interval
        return orders_pb2.ExportResponse()

await (
    client.serve(orders_stub.orders_handlers(MyOrders()))
    .group("billing")
    .only([orders_stub.Orders.CREATE, orders_stub.Orders.EXPORT])    # optional subset
    .capacity(8)
    .drain_timeout(60.0)                                             # seconds
    .label("zone", "eu-west-1a")
    .run()                                                           # run_until(awaitable) stops on a shutdown signal
)
```

- A declared error is raised (the exception class built from the generated union, with `message=` and `retryable=`); any other exception ends the attempt `RESPONDER_FAILED` (logged locally; a sanitized detail is sent).
- `ctx` (`ostrel.Ctx`) properties and methods: `call_id`, `attempt`, `idempotency_key`, `deadline` (a float), `attempt_deadline`, `declared_errors`, `request_type`, `response_type`, `client`, `user`, `tenant`, `metadata`, `forwarded_token`; and the methods `is_cancelled()`, `cancellation()`, `cancelled_error()`, `await cancelled()` and `progress(percent=None, message="")`. **`is_cancelled` and `cancellation` are methods, not properties**: `if ctx.is_cancelled:` is always true (a bound method), so a Handler written that way cancels on every call.
- A progress report has two fields: `percent` (an `int` from 0 to 100, or `None` for a message alone) and `message` (at most 256 characters). `ctx.progress(...)` sends at most one report a second per attempt (the latest replaces those in between); a report outside those limits is dropped and the first such is logged. A Caller's `on_progress` receives `ostrel.Progress` with `percent`, `message` and `at`.
- `run()` and `run_until(awaitable)` are coroutines (`await` them, or run them as a task); `.ready()` is a plain method called before running, returning a `Ready` whose `await ready.wait()` completes once the node accepted every registration and raises if the responder ended first.
- Streaming Handlers receive `ostrel.Incoming` / `ostrel.Sender` of their shape (see the generated abstract methods). `.and_serve(other_handlers)`, `.responder_label(..)` and `.ready()` also exist. Run it under your shutdown handling so SIGTERM drains; `drain_timeout` must fit the platform's termination grace. `AT_LEAST_ONCE` Handlers must be idempotent (redelivery).
- A Handler subclass must implement **every** op of the generated handler base class, whatever `.only(...)` limits. Each op is an `@abstractmethod` of an `ABC`, so a missing one fails at instantiation with `TypeError`, and `*_handlers(handler)` binds every method; `.only()` decides what is served, not what must exist. The Handler above is abbreviated to the two ops it serves: give each other op a stub that raises `NotImplementedError`.
- Production shutdown: `run()` never ends by itself; wire the signal to `run_until(awaitable)`, which on completion stops taking invocations, waits up to `drain_timeout` for the Handlers, gives up the registration and closes the session:

```python
async def main() -> None:
    stop = asyncio.Event()
    asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, stop.set)
    async with await ostrel.Ostrel.connect(config) as client:
        serve = client.serve(orders_stub.orders_handlers(MyOrders())).group("billing")
        await serve.run_until(stop.wait())          # returns once drained
```

## Testing

`ostrel.testkit` (the `testkit` extra) starts a real node (`ostrel dev`) from a released-image container through Testcontainers, or from a local binary.

- Needs Docker reachable, **or** `OSTREL_BIN` naming an `ostrel` binary; `OSTREL_IMAGE` selects an image other than the released one (default `ghcr.io/naharoo/ostrel:<the SDK's version>`). It is ready only at the node's line `this node is ready`. When nothing can start a node the example fixtures skip (check `ostrel.testkit.skip_reason`).

```python
import pytest
from ostrel.testkit import start_node
from acme.orders.v1 import orders_ostrel as orders_stub, orders_pb2
import ostrel

@pytest.fixture
def node():
    with start_node() as started:                        # blocking; stops the node on exit
        yield started

@pytest.mark.asyncio                                      # or your project's async test marker
async def test_no_responder_ends_no_responders_not_executed(node):
    node.push(orders_stub.DESCRIPTOR_SET)                # pushes the contract through the control port
    request = orders_pb2.CreateOrderRequest(order_id="o-1", sku="sku", quantity=1)
    async with await node.connect() as client:           # an Ostrel connected as a dev client
        with pytest.raises(ostrel.CallFailed) as raised:
            await orders_stub.OrdersClient(client).create(request)
    assert raised.value.code == ostrel.OutcomeCode.NO_RESPONDERS
    assert raised.value.executed == ostrel.Executed.NO
```

`node.config(client_id=...)` gives the `Config` the kit's client uses (the kit's default client id is `"ostrel-testkit"`; a dev node takes any id with any secret); `node.push` raises on a refused contract. To test a Responder, serve a Handler on a client from `node.connect()` (wait on `.ready()`) and call it from a second client. One node per test file is cheaper than one per test; wait on conditions, not sleeps. A compact Responder test (reusing the `node` fixture and `MyOrders` above; a declared error reaches the Caller as the exception, and nothing sleeps):

```python
import asyncio

@pytest.mark.asyncio
async def test_a_duplicate_order_is_a_declared_error(node):
    node.push(orders_stub.DESCRIPTOR_SET)
    stop = asyncio.Event()
    async with await node.connect() as responder, await node.connect() as caller:
        serve = responder.serve(orders_stub.orders_handlers(MyOrders())).group("billing").capacity(2)
        ready = serve.ready()                                  # ask before running
        running = asyncio.ensure_future(serve.run_until(stop.wait()))
        await ready.wait()                                     # the node holds the registration
        request = orders_pb2.CreateOrderRequest(order_id="o-1", sku="sku", quantity=1)
        await orders_stub.OrdersClient(caller).create(request)
        with pytest.raises(orders_stub.OrdersCreateOrderAlreadyExists):
            await orders_stub.OrdersClient(caller).create(request)
        stop.set()                                             # drains
        await running
```


## Notes

- The SDK ships `py.typed`; the generated stubs are annotated, so a type checker sees your contract's exact types.
- Tracing uses the OpenTelemetry API only; install your own provider before connecting.
