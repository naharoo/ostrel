# Contracts, calling and serving

Everything between writing a contract and running it: declaring operations and their policy in protobuf, generating code, calling the ops from Rust, and serving them from Rust. Normative details: [§8](../spec/08-contracts-idl.md) (IDL), [§9](../spec/09-registry.md) (Registry), [§10](../spec/10-op-policy.md) (every policy field), [§30](../spec/30-sdks-codegen.md) (SDKs and codegen).

## Contracts

A contract is a plain protobuf package with a major version suffix (`acme.orders.v1`), registered with Ostrel's built-in Registry. The operations are ordinary `service`/`rpc` declarations; everything Ostrel enforces about them — timeouts, delivery, retries, idempotency, authorization, quotas, streams — is declared on the op with the `ostrel.op` custom option.

### A sample contract

```proto
syntax = "proto3";
package acme.orders.v1;

import "ostrel/options.proto";

service Orders {
  // service_defaults apply to every op of the service unless the op overrides them.
  option (ostrel.service_defaults) = {
    // Overall call timeout: the deadline is admission + timeout.
    timeout: "30s"
    // CEL rule deciding who may *serve* these ops: here, only clients
    // whose registered label `team` is "orders" may register as Responders.
    authz: { serve: "client.labels.team == 'orders'" }
  };

  // A write: delivered at least once, deduplicated by order id, retried on
  // transient failures, with typed business errors.
  rpc Create(CreateOrderRequest) returns (CreateOrderResponse) {
    option (ostrel.op) = {
      // AT_LEAST_ONCE: if a Responder dies mid-attempt, the call is
      // redelivered to another one (default is AT_MOST_ONCE).
      delivery: AT_LEAST_ONCE
      idempotency: {
        // The idempotency key is read from the request's `order_id` field
        // (the alternative, `key_header: true`, takes it out-of-band:
        // a gRPC header field / the HTTP Idempotency-Key header).
        key_field: "order_id"
        // How long the dedup record lives: a duplicate within 24h joins
        // the original call and gets its stored result.
        window: "24h"
        // CEL expression computing the key's namespace, so two tenants
        // using the same order id never collide.
        scope: "tenant"
      }
      retry: {
        // Total attempts including the first; 1 would mean no retries.
        max_attempts: 3
        // Exponential backoff between attempts: 200ms, then x2 up to 10s,
        // each wait drawn uniformly from [0, computed] (FULL jitter).
        backoff: { initial: "200ms" multiplier: 2.0 max: "10s" jitter: FULL }
        // Which attempt outcomes are retried; everything else is final.
        // APP_ERROR_RETRYABLE retries only declared errors the Handler
        // marked retryable; RESPONDER_LOST is allowed because the op is
        // AT_LEAST_ONCE.
        retry_on: [NO_RESPONDERS, OVERLOADED, APP_ERROR_RETRYABLE, RESPONDER_LOST]
      }
      // Declared application errors: message types the Handler may return
      // and the Caller receives typed, as part of the generated error union.
      errors: ["OrderAlreadyExists", "InsufficientStock"]
      // CEL rule deciding who may *call* the op, over the user's mapped
      // attributes and the decoded request.
      authz: { call: "'orders.write' in user.scopes && user.tenant == request.tenant_id" }
      // Visibility labels: the op exists only on listeners whose `expose`
      // list includes one of these.
      expose: ["internal", "public"]
    };
  }

  // A long-running job: callers attach, detach and watch progress.
  rpc Export(ExportRequest) returns (ExportResponse) {
    option (ostrel.op) = {
      // Long timeouts are fine: the call survives node restarts.
      timeout: "45m"
      // The Handler must report progress at least this often, or the
      // attempt is considered stuck (PROGRESS_TIMEOUT).
      progress_interval: "60s"
      expose: ["public"]
    };
  }

  // A server stream with credit-based flow control.
  rpc Watch(WatchRequest) returns (stream OrderEvent) {
    option (ostrel.op) = {
      timeout: "4h"
      stream: {
        // At most 128 items in flight before the consumer must drain.
        window_items: 128
        // A stream with no item in either direction for 10m is ended.
        idle_timeout: "10m"
      }
    };
  }

  // A Broadcast: one Responder in every group answers.
  rpc QuoteAll(QuoteRequest) returns (QuoteResponse) {
    option (ostrel.op) = {
      // BROADCAST delivers one invocation per group (default is UNICAST:
      // one Responder in one group).
      dispatch: BROADCAST
      // The Collect Policy decides the call: here it is decided as soon
      // as 2 branches answered OK (also available: ALL, FIRST_OK).
      collect: { policy: QUORUM quorum: 2 }
      timeout: "5s"
    };
  }
}

message CreateOrderRequest { string order_id = 1; string tenant_id = 2; repeated Item items = 3; }
message CreateOrderResponse { string order_id = 1; }
message OrderAlreadyExists { string order_id = 1; }
message InsufficientStock { string sku = 1; int32 available = 2; }
```

Things to notice:

- **Exchange pattern is derived** from `stream`: nothing to configure.
- **Declared errors** (`errors: [...]`) are message types; they reach the Caller typed, as part of the generated error union. Any other error a Handler returns ends the call `RESPONDER_FAILED` and never leaks to the Caller.
- **Policy is layered**: built-in defaults ← cluster defaults ← `service_defaults` ← the op's options ← group overrides ← caller tightening. A Caller can only tighten (shorter timeout, fewer attempts), never loosen.
- **CEL everywhere a decision is data-dependent**: authorization, idempotency scope, quota keys, group targeting — compiled and type-checked at push time.

### Checking and pushing

```sh
ostrel contract check --package acme.orders.v1 orders.proto # dry run against the cluster (Admin API)
ostrel contract check --offline --package acme.orders.v1 orders.proto # local-only: no breaking-change check
ostrel contract push --package acme.orders.v1 orders.proto
```

A push runs the whole pipeline — parse and link, ownership, naming, options, semantic rules, CEL compilation, caps, servability, breaking-change check — and stops at the first failure, reporting each violation with a stable rule code and element path (`acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on`). Within a major version, breaking changes are refused; a breaking change means a new package (`v2`), which is an unrelated contract served side by side. Who may push which packages is governed by `registry.ownership` rules in the cluster config — a CI identity (e.g. a GitHub Actions OIDC token) can be allowed to push exactly its own packages.

Accepted pushes become immutable, numbered **revisions**; every node picks them up without a restart, and every call is validated against a specific revision.

### Code generation

Messages come from each language's standard protobuf generator (Rust: `prost`); Ostrel stubs — a typed client per service, a Handler trait per service, declared-error unions, op constants, the embedded descriptor set — come from `protoc-gen-ostrel`, which is the `ostrel` binary behind a symlink:

```sh
protoc --ostrel_out=lang=rust,rust_messages_path=crate::pb:src/gen orders.proto
```

or with buf:

```yaml
# buf.gen.yaml
plugins:
  - local: protoc-gen-ostrel
    out: src/gen
    opt: [lang=rust, rust_messages_path=crate::pb]
```

Rust projects can instead drive it from `build.rs` through the `ostrel-codegen` library hooked into `prost_build`. Generated code embeds the contract's content hash and declares the SDK version range it needs, so a mismatch fails at build time, not at runtime.

## Calling operations (Rust)

The Caller side of the Rust SDK: one `Client` for the connection, auth and reliability, and a generated typed client per service on top of it. The API shape is normative in [§30.5](../spec/30-sdks-codegen.md); outcome semantics in [§12](../spec/12-outcomes.md).

### Connect

```rust
use ostrel_sdk::Client;

let ostrel = Client::from_env().await?;        // OSTREL_ENDPOINT + credentials, see the connecting guide
let orders = OrdersClient::new(&ostrel);       // generated; infallible — contract hash and runtime
                                               // range were checked when this code was built
```

### Request-response

```rust
let res: Result<pb::CreateOrderResponse, CallError<OrdersCreateError>> = orders
    .create(request)
    .on_behalf_of(user_jwt)                    // optional end-user identity
    .timeout(Duration::from_secs(10))          // tighten only; the contract holds the ceiling
    .metadata("x-ostrel-meta-region", "eu")
    .await;

match res {
    Ok(response) => tracing::info!("created {}", response.order_id),
    Err(CallError::App(declared)) => match declared.error() {
        // the op's declared errors, typed; declared.message(), .is_retryable(), .executed()
        OrdersCreateError::InsufficientStock(stock) => tracing::info!("short of {}", stock.sku),
        OrdersCreateError::OrderAlreadyExists(_) => tracing::info!("{}", declared.message()),
    },
    Err(CallError::Ostrel(failure)) => {
        if failure.code() == OutcomeCode::DeadlineExceeded {
            tracing::info!("too late; executed: {:?}", failure.executed());
        } else {
            tracing::info!("ended {:?}", failure.code());
        }
    }
}
```

Three distinct endings, by design: the typed response, a **declared error** of the op (business outcomes the contract names), or an Ostrel **failure** carrying the outcome code, the attempt count and `executed` — whether a Handler ran (`YES`, `NO`, `UNKNOWN`), which is what decides whether repeating the call is safe.

Retries never appear in this code: they are declared in the contract and run inside Ostrel. If the op retries three times across two Responders, the Caller sees one `.await`.

### Idempotency

For a `key_field` op the stub checks the field is set before sending. For a `key_header` op with `AT_LEAST_ONCE`, either supply the key or let the stub generate one per logical call:

```rust
orders.create(request).idempotency_key("o-42").await
```

A duplicate within the dedup window joins the original call and gets its stored result — the Handler does not run twice.

### Long calls: handles, attach, detach, cancel

A call is not tied to the process that started it.

```rust
let handle = orders.create(order).start().await?;   // returns once Ostrel accepted the call
tracing::info!("running as {}", handle.call_id());

let ended = handle.result().await;                   // or:
handle.cancel("user aborted").await;                 // ask every party's call to stop
handle.detach();                                     // stop waiting; the call keeps running

// later — any process, any node:
match orders.attach_create(call_id).await? {
    OrdersCreateAttachment::Running(joined) => joined.detach().await,
    OrdersCreateAttachment::Ended(ended) => tracing::info!("{ended:?}"),
}
```

Connection breaks are invisible here: after acceptance the SDK re-attaches through any break, to any node, until the call answers or its deadline passes.

### Progress

```rust
let res = orders
    .create(request)
    .on_progress(|report| tracing::info!("{:?}% — {:?}", report.percent(), report.message()))
    .await;
```

### Broadcast

A Broadcast op is delivered to one Responder in every group; the Collect Policy decides the call. The generated call has no plain `.await` — read branches as they end, or collect the decided call:

```rust
let notices = NoticesClient::new(&ostrel);

let mut branches = notices.announce(total).branches().await?;   // Stream of branch results
while let Some(branch) = branches.next().await {
    tracing::info!("{}: {:?}", branch.group(), branch.outcome());
}

let all = notices.announce(total).collect().await?;             // the decided call, branches kept
tracing::info!("{:?} from {} branches", all.outcome(), all.branches().len());
```

### Streams

```rust
// request-stream: a typed Stream; credits are granted as you consume
let mut events = orders.watch(req).await?;
while let Some(event) = events.next().await {
    tracing::info!("{:?}", event?);
}

// stream-request / channel: a Sink to send on, a Stream (or response future) to read
let (tx, rx) = orders.sync().open().await?;
```

Flow control is credit-based in both directions and bounded by the op's `stream` options; a slow consumer slows the producer, never floods a buffer. Streams do not survive a broken connection: an interruption surfaces as `STREAM_INTERRUPTED` and a new call starts a new stream ([§16](../spec/16-streaming.md)).

### Targeted ops

An op with `group_selection: { mode: TARGETED }` and no CEL target takes the group from the Caller:

```rust
orders.create(request).target_group("billing-eu").await
```

## Serving operations (Rust)

The Responder side of the Rust SDK: implement the generated Handler trait, hand it to `serve`, and the runtime does the rest — the Session to Ostrel, registration, capacity credits, heartbeats, leases, resume after a reconnect, and drain. The API shape is normative in [§30.7](../spec/30-sdks-codegen.md); Responder semantics in [§18](../spec/18-responders.md).

### Implement the Handler trait

One trait per service, one method per op, generated from the contract:

```rust
struct MyOrders {
    store: OrderStore,
}

impl OrdersHandler for MyOrders {
    async fn create(
        &self,
        ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>> {
        tracing::info!("attempt {:?} of {}", ctx.attempt(), ctx.call_id());
        if self.store.exists(&request.order_id).await? {
            return Err(OrdersCreateError::OrderAlreadyExists(pb::OrderAlreadyExists {
                order_id: request.order_id,
            })
            .into());
        }
        let order = self.store.insert(request).await?;
        Ok(pb::CreateOrderResponse { order_id: order.id })
    }

    async fn export(
        &self,
        ctx: Ctx,
        request: pb::ExportRequest,
    ) -> Result<pb::ExportResponse, HandlerError<OrdersExportError>> {
        let chunks = self.store.chunks(&request).await?;
        for (done, chunk) in chunks.iter().enumerate() {
            if ctx.is_cancelled() {
                return Err(ctx.cancelled_error());
            }
            self.store.export(chunk).await?;
            ctx.progress(Some((done * 100 / chunks.len()) as u8), "exporting");
        }
        Ok(pb::ExportResponse::default())
    }
}
```

What `Ctx` tells a Handler: `call_id()`, `attempt()`, `idempotency_key()`, `deadline()`, `attempt_deadline()`, `client()`, `user()`, `tenant()`, `metadata()`, `forwarded_token()`. What a Handler tells back: `progress(percent, message)` and whether it was stopped (`is_cancelled()` / `cancelled().await`).

#### How errors map to outcomes

- Returning a **declared error** of the op (built with `.into()` from the generated union) ends the call `APP_ERROR` and reaches the Caller typed; `.retryable()` marks it for policy-driven retry, `.with_message(..)` carries a message.
- Any other error — a `?` on your own work, a panic — ends the attempt `RESPONDER_FAILED`: the stack trace is logged locally, a sanitized detail is sent, the Caller never sees internals, and the Responder keeps serving.

#### Cancellation

`ctx.cancelled()` fires when the call is cancelled, its deadline passes, or the stream ends. A cooperative Handler checks it at its own pace and returns `ctx.cancelled_error()`; the runtime acknowledges the stop to the node. A Handler that ignores it runs until the attempt's `stop_grace` ends it.

### Serve

```rust
ostrel
    .serve(MyOrders { store }.handlers())
    .group("billing")                          // the group this instance serves in
    .only(&[Orders::CREATE, Orders::EXPORT])   // optional subset of the contract's ops
    .capacity(8)                               // in-flight attempts this instance accepts
    .drain_timeout(Duration::from_secs(60))    // how long a drain waits for running Handlers
    .label("zone", "eu-west-1a")               // shown in the UI, kept on every attempt
    .run()
    .await?;
```

- **Group**: instances registering under the same group name are one load-balanced pool; different groups are independent — a Broadcast reaches one instance per group, a `PREFERRED`/`TARGETED` unicast picks among groups. Scaling out is just starting more instances in the same group.
- **Capacity** is a credit the instance advertises; Ostrel never pushes more in-flight attempts than it granted. Backpressure, not queuing in your process.
- One process may serve several contracts on one Session: chain `.and_serve(other.handlers())` and narrow each registration with the calls that follow it. A process may also be a Caller and a Responder at once.
- `run()` resolves when the Responder ends; to know when every registration was accepted, take `Serve::ready()` and await it alongside.

### Lifecycle you get for free

- **Heartbeats and leases**: the runtime renews them; if the process dies mid-attempt, the lease expires and an `AT_LEAST_ONCE` call is redelivered to another instance — which is why such Handlers should be idempotent (the contract's `idempotency` option gives them the key).
- **Resume**: a reconnect (network blip, node drain) re-binds the registrations and the in-flight attempts to a new Session; running unary Handlers are not interrupted, pending results are re-sent.
- **Drain**: on shutdown the runtime stops claiming new work, lets running Handlers finish within `drain_timeout`, and only then exits — wire it to SIGTERM and rolling restarts lose nothing.

### Streaming Handlers

A streaming op's Handler receives a `Sender` for the outgoing direction; `send` awaits credits, so a slow Caller slows the Handler instead of filling memory:

```rust
async fn watch(
    &self,
    ctx: Ctx,
    req: pb::WatchRequest,
    out: Sender<pb::OrderEvent>,
) -> Result<(), HandlerError<OrdersWatchError>> {
    let mut feed = self.store.feed(&req).await?;
    while let Some(event) = feed.next().await {
        out.send(event).await?;
    }
    Ok(())
}
```

### Testing a Responder

`ostrel-testkit` starts a complete in-process node — in-memory Backend, permissive auth, OS-picked loopback ports, optionally a manual clock — so a test registers real Handlers and makes real calls with no Docker and no sleeps ([§30.10](../spec/30-sdks-codegen.md)):

```rust
let node = ostrel_testkit::Node::start().await?;
node.push_contract(ORDERS_DESCRIPTOR_SET).await?;
let ostrel = node.client().await?;
```
