# 0257. The generated stubs of the three streaming patterns, and the text the spec shows for them

- Status: Accepted
- Date: 2026-12-12

## Context

`ostrel-codegen` refuses an op whose exchange pattern is not request-response ([ADR 0253](0253-a-streaming-call-of-the-rust-caller-is-a-stream-of-items-and-a-sender-whose-send-awaits-credit-and-it-is-never-recovered.md) and [0255](0255-a-streaming-handler-reads-its-items-from-an-incoming-stream-and-writes-them-to-a-sender-that-waits-for-credit.md) give the runtime). The spec's streaming blocks ([§30.5](../spec/30-sdks-codegen.md), [§30.7](../spec/30-sdks-codegen.md)) are `[SD]` and uncompiled; the milestone requires them to be the text of files the build compiles, and says that where the real API must differ the spec changes in the same commit and the pull request lists it.

## Decision

1. **Client stubs, one method per op as for request-response.** A request-stream op `watch` is `orders.watch(request)`, a builder with the options of every call (`on_behalf_of`, `timeout`, `metadata`) whose `.await` answers `Result<OrdersWatchEvents, CallError<OrdersWatchError>>`; `OrdersWatchEvents` is a stream of `Result<pb::OrderEvent, CallError<OrdersWatchError>>` with `call_id()`, `cancel(reason)` and an inherent `next()`. A stream-request `sync` is `orders.sync()`, the same options, and `.open().await` answers `Result<(OrdersSyncSender, OrdersSyncResponse), CallError<OrdersSyncError>>`, where the sender has `send(item)` and `close()` and the response is a future of `Result<pb::Receipt, CallError<..>>`; `.first(item)` names a first item carried in the header. A channel is the same, with a stream of items in place of the response future.
2. **Streaming ops have no `start()`, no `attach_<op>`, no `on_progress` and no idempotency key**: they are `AT_MOST_ONCE`, never re-attached and never resubmitted ([§16.1](../spec/16-streaming.md)); the generator refuses a streaming op that declares `idempotency` or a `dispatch` other than unicast with the same message a contract error uses.
3. **Handler trait methods** have the signatures of [ADR 0255](0255-a-streaming-handler-reads-its-items-from-an-incoming-stream-and-writes-them-to-a-sender-that-waits-for-credit.md) decision 1, with `Incoming<pb::In>` and `Sender<pb::Out>` typed by the stub. The `.handlers()` stub builds the handler with the pattern of the op, so a registration of a streaming op carries the contract's pattern.
4. **The runtime range** is declared per generated module, as today: a module that has a streaming op requires the first runtime that has the streaming entry points; `require_runtime`'s range is raised once, in the module the generator writes, and the golden stub changes with it.
5. **The spec text.** §30.5's streaming block is replaced by the compiled lines of `caller_api.rs` (request-stream `.await?` loop; stream-request `open().await?`, `send`, `close`, `response.await`; channel), and §30.7's by the compiled handler of `responder_api.rs`; the `[SD]` sentence and "not compiled until then" go. Where the compiled text differs from the sketch (`tx: Sink<Item>` becomes `send`/`close`; `rx` is typed by pattern), the change is listed for the pull request.

## Consequences

- The example contract of the testkit gains three streaming ops, so the stubs are compiled against the SDK as every shape is.
