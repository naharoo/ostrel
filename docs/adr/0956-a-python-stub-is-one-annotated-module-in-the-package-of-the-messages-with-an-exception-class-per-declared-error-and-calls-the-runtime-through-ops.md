# 0956. A Python stub is one annotated module in the package of the messages, with an exception class per declared error, calling the runtime through ops

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md) makes a foreign-language stub declarative. Python needs its own place for the output, its own way to reach the `_pb2` modules of the official generator, and the surface of the `ostrel` package the stub calls, which `sdks/python` implements.

## Decision

**Place and names.** One module per contract, in the directory of the message package, named for the contract's first file: `acme/orders/v1/orders_ostrel.py`. The message package is `python_package` when given, else the contract's package; each `_pb2` module the stub needs is imported as `from acme.orders.v1 import orders_pb2 as _pb0`, in the order of the files' names. Everything the stub imports is aliased with a leading underscore (`_sdk`, `_abc`, `_Final`), so a name of the contract cannot collide with an import. A service is a class of op ids (`Orders.CREATE`), `OrdersClient`, `OrdersHandler` (an abstract class, one `async` method per op) and the function `orders_handlers(handler)`; per op, a base exception `OrdersCreateError` and the module-private op `_orders_create_op`. The module also holds `CONTENT_HASH`, `REQUIRED_RUNTIME` and `DESCRIPTOR_SET` (base64 in literals of 76 characters, decoded once on import). The module is annotated, so no `.pyi` is generated; the package marks itself `py.typed`.

**Errors.** Each declared error is an exception class under the op's base, `class OrdersCreateInsufficientStock(OrdersCreateError, _sdk.Declared[_pb0.InsufficientStock])`, carrying `type_name` and `message_type` for the runtime to decode into and the message as the exception's payload; a caller catches the class. The runtime adds the message, the retryability and `executed` to `DeclaredError`.

**Calls.** `await client.create(request, **options)` answers the response or raises; `start_create` answers a `CallHandle`, `attach_create(call_id)` an `Attachment`; a Broadcast op has `x_branches` and `x_collect`; a request-stream is a plain `def` answering a `ServerStream`, the other two streams a `def` taking `first=` and answering a `ClientStream` or a `BidiStream`. `**options: Unpack[CallOptions]` is the options of a call. A deprecated op warns with `DeprecationWarning` when it is called.

**Checks.** The stub calls `_sdk.require_runtime(REQUIRED_RUNTIME)` when it is imported, before any op is declared ([ADR 0953](0953-a-stub-generated-for-another-runtime-fails-at-the-first-point-its-language-binds-it-to-the-runtime.md)). The emptiness of a key field is a module-private function of the request (`HasField` for a message or an explicit-presence integer, `== ""` or `== b""` for text and bytes, `getattr` where the field's name is a keyword), which the runtime calls before it sends.

**The surface** the stub uses from `ostrel`: `Ostrel` with `call`, `start`, `attach`, `branches`, `collect` (all `async`), `request_stream`, `stream_request` and `channel`; `CallOptions`; `CallHandle`, `Attachment`, `Branches`, `Collected`, `ServerStream`, `ClientStream`, `BidiStream`; `DeclaredError` and `Declared`; `KeyField(path, is_empty)`; the op classes `UnaryOp`, `BroadcastOp`, `RequestStreamOp`, `StreamRequestOp` and `ChannelOp`, generic in the request, the response and the op's base exception, built with keywords (`id`, `content_hash`, `request_type_name`, `request`, `response`, `errors`, and when they apply `at_least_once`, `keying`, `key_field`, `targets_group`, `deprecated`); `Ctx`, `Sender`, `Incoming`, `Handlers` and the handler builders `unary_handler`, `request_stream_handler`, `stream_request_handler` and `channel_handler`; and `require_runtime`.

## Consequences

The generated module imports without a runtime or messages only on a machine that has both; nothing in it runs but the check and the construction of the op values. The golden was imported against permissive fakes of `ostrel` and the messages, and compiled by Python 3.11; it has not run against the real runtime, which package 9f brings.
