# Rust SDK

The reference SDK: every other SDK ports its behaviour. For the normative API shape fetch `docs/spec/30-sdks-codegen.md` and `docs/guide/contracts.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`). The four SDK references are parallel: install, connect, call, serve, test.

## Contents

- [Install](#install)
- [Connect and configuration](#connect-and-configuration)
- [Calling ops](#calling-ops)
- [Serving ops](#serving-ops)
- [Testing](#testing)
- [Notes](#notes)

## Install

```toml
[dependencies]
ostrel-sdk = "<the version matching the gateway>"
prost = "0.14"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "signal"] }
```

Stubs come from `ostrel-codegen` in `build.rs` or the plugin (`references/codegen.md`). The SDK and the gateway share one version line; a gateway rejects an SDK minor older than its support window (`REJECTED/SDK_UNSUPPORTED`), and generated stubs refuse to compile against a runtime outside the range they declare.

## Connect and configuration

```rust
use ostrel_sdk::Client;

let ostrel = Client::from_env().await?;          // OSTREL_ENDPOINT + credentials; fetches the first token
let orders = OrdersClient::new(&ostrel);         // generated; infallible: the hash and range were checked at build time
```

`Client::connect(&Config)` takes a `Config` built in code; programmatic settings override the environment. Tokens refresh automatically at two thirds of their lifetime (federation re-reads the projected token file each time) and open Sessions are re-authenticated; the CA file is re-read on its own clock.

| Variable | Meaning | Default |
|---|---|---|
| `OSTREL_ENDPOINT` | the gRPC listener, e.g. `http://ostrel.ostrel.svc:7700` | required |
| `OSTREL_TOKEN_ENDPOINT` | the token endpoint | `<endpoint>/oauth2/token` |
| `OSTREL_AUTH` | `federation`, `client_secret`, `private_key_jwt` | `federation` if the assertion file exists, else an error |
| `OSTREL_CLIENT_ASSERTION_FILE` | the projected service-account token (federation) | `/var/run/secrets/ostrel/token` |
| `OSTREL_CLIENT_ID` | client id | optional for federation |
| `OSTREL_CLIENT_SECRET` | client secret | for `client_secret` |
| `OSTREL_PRIVATE_KEY` / `OSTREL_PRIVATE_KEY_FILE`, `OSTREL_KEY_ID` | the private JWK, or a file holding it | for `private_key_jwt` (also needs the client id) |
| `OSTREL_TLS_CA_FILE` | CA bundle for a TLS endpoint | system roots; plaintext inside a mesh |

Credentials are the user's: never write a secret value into code, a manifest or your answer; reference the variable.

## Calling ops

```rust
let res: Result<pb::CreateOrderResponse, CallError<OrdersCreateError>> = orders
    .create(request)
    .on_behalf_of(user_jwt)                      // optional end-user identity
    .timeout(Duration::from_secs(10))            // tighten only
    .metadata("x-ostrel-meta-region", "eu")      // custom metadata (an allowed prefix)
    .await;

match res {
    Ok(response) => tracing::info!("created {}", response.order_id),
    Err(CallError::App(declared)) => match declared.error() {
        OrdersCreateError::InsufficientStock(stock) => tracing::info!("short of {}", stock.sku),
        OrdersCreateError::OrderAlreadyExists(_) => tracing::info!("{}", declared.message()),
    },                                           // also declared.is_retryable(), declared.executed()
    Err(CallError::Ostrel(failure)) => {
        tracing::info!("ended {:?}, executed {:?}", failure.code(), failure.executed());
    }
}
```

Two more options exist only where the op's policy has them: `.idempotency_key(String)` on an op that declares `key_header` idempotency (a `key_field` op reads the request field and has no such method), and `.target_group(GroupName)` on a `TARGETED` op (build the name with `"billing-eu".parse::<GroupName>()?`, `GroupName` from `ostrel_sdk::identifiers`). For example `ledger.post(total).idempotency_key("p-42".to_owned()).await` and `quotes.create(req).target_group("billing-eu".parse()?).await`.

Three distinct endings: the typed response, a **declared error** of the op, or an Ostrel **failure** with the outcome code, attempt count and `executed` (`YES`, `NO`, `UNKNOWN`: whether repeating is safe). For a `key_field` op the stub refuses locally (`INVALID_ARGUMENT`) a request whose key field is empty; for a `key_header` `AT_LEAST_ONCE` op it generates a UUIDv4 key per logical call unless you set one.

**Long calls, attach, detach, cancel** (every unary op that is not a Broadcast; a streaming op has none):

```rust
let handle = orders.create(order).start().await?;     // returns once the call was accepted
let call_id = handle.call_id();
// A handle is consumed by one of these, so pick the path you need:
let ended = handle.result().await;                    // wait for the end; typed like the awaited call (takes the handle)
// handle.cancel("user aborted").await?;              // borrows the handle: asks the call to stop, returns Result<CallSnapshot, CancelError>
// handle.detach().await;                             // takes the handle: stop waiting; the call keeps running
match orders.attach_create(call_id).await? {          // any process, any node
    OrdersCreateAttachment::Running(joined) => joined.detach().await,
    OrdersCreateAttachment::Ended(ended) => tracing::info!("{ended:?}"),
}
```

After acceptance the SDK re-attaches through connection breaks to any node until the call answers or its deadline passes.

**Progress** (any non-streaming call): `.on_progress(|report| tracing::info!("{:?} {:?}", report.percent(), report.message()))`.

**Broadcast**: no plain `.await`.

```rust
let mut branches = notices.announce(total).branches().await?;   // a Stream of branch results as each ends
while let Some(branch) = branches.next().await {
    tracing::info!("{}: {:?}", branch.group(), branch.result());
}
let all = notices.announce(total).collect().await?;             // the decided call; all.outcome() is the decided response, all.branches() the branch results
```

**Streams** (never retried, never recovered: a break is `STREAM_INTERRUPTED`; a new call starts a new stream; credit flow means a slow consumer slows the producer):

```rust
let mut events = orders.watch(req).await?;            // request-stream: a Stream of Result<Item, CallError<E>>
while let Some(event) = events.next().await { tracing::info!("{:?}", event?); }

let (mut tx, response) = feed.sync().open().await?;   // stream-request: send awaits credit; close half-closes
tx.send(item).await?; tx.close()?; let digest = response.await?;

let (mut tx, mut rx) = feed.chat().open().await?;     // channel: items both ways; optional .first(item) before open()
```

A `Sender` dropped unclosed cancels the call. `.first(item)` carries the first item in the call header.

## Serving ops

Implement the generated Handler trait (one method per op) and hand it to `serve`:

```rust
struct MyOrders { store: OrderStore }

impl OrdersHandler for MyOrders {
    async fn create(&self, ctx: Ctx, request: pb::CreateOrderRequest)
        -> Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>>
    {
        tracing::info!("attempt {:?} of {}", ctx.attempt(), ctx.call_id());
        if self.store.exists(&request.order_id).await? {
            return Err(OrdersCreateError::OrderAlreadyExists(pb::OrderAlreadyExists { order_id: request.order_id }).into());
        }
        let order = self.store.insert(request).await?;          // an undeclared error: ends RESPONDER_FAILED
        Ok(pb::CreateOrderResponse { order_id: order.id })
    }

    async fn export(&self, ctx: Ctx, request: pb::ExportRequest)
        -> Result<pb::ExportResponse, HandlerError<OrdersExportError>>
    {
        let chunks = self.store.chunks(&request).await?;
        for (done, chunk) in chunks.iter().enumerate() {
            if ctx.is_cancelled() { return Err(ctx.cancelled_error()); }
            self.store.export(chunk).await?;
            ctx.progress(Some((done * 100 / chunks.len()) as u8), "exporting");   // counts for progress_interval
        }
        Ok(pb::ExportResponse::default())
    }
}

ostrel
    .serve(MyOrders { store }.handlers())
    .group("billing")                         // instances of one group are one load-balanced pool
    .only(&[Orders::CREATE, Orders::EXPORT])  // optional subset of the contract's ops
    .capacity(8)                              // in-flight attempts; Ostrel never sends more than it was granted
    .drain_timeout(Duration::from_secs(60))   // wait for running Handlers on shutdown
    .label("zone", "eu-west-1a")              // shown in the UI, kept on every attempt
    .and_serve(other.handlers())              // another contract on the same Session; following calls narrow it
    .run_until(shutdown)                      // `shutdown`: a future that completes on SIGTERM; `.run()` never drains
    .await?;
```

- `Ctx` offers `call_id()`, `attempt()`, `idempotency_key()`, `deadline()`, `attempt_deadline()`, `client()`, `user()`, `tenant()`, `metadata()`, `forwarded_token()` (only when the op sets `forward_token`), `declared_errors()`, `is_cancelled()`, `cancelled().await`, `cancelled_error()`, `progress(percent, message)` (a percentage over 100 or a message over 256 characters is dropped).
- A declared error is built from the generated union with `.into()`; `.retryable()` vouches nothing was committed so `APP_ERROR_RETRYABLE` retries; `.with_message(..)` carries a message. `?` on your own work ends the attempt `RESPONDER_FAILED` (trace logged locally, a sanitized detail sent).
- `ctx.cancelled()` fires on cancel, deadline, or stream end; a Handler that ignores it runs until `stop_grace` ends it. Return `ctx.cancelled_error()` to stop.
- Streaming Handlers: `watch(&self, ctx, request, out: Sender<Item>)` (`out.send(item).await?` waits for credit), `sync(&self, ctx, items: Incoming<Item>) -> Result<Response, _>` (take items with `items.next().await`; the stream ends when the Caller half-closes), `chat(&self, ctx, items, out)`.
- `run()` takes no signal and serves until a failure ends the Responder; pass your shutdown signal to `run_until(shutdown)` (a `Future<Output = ()> + Send + 'static`) so a SIGTERM drains instead of killing running attempts (the Handler's `drain_timeout` must fit the platform's termination grace). `Serve::ready()` gives a signal that completes once the node accepted every registration, and fails with the error that ended the Responder if it ended first.
- Lifecycle for free: heartbeats and leases (a dead process's `AT_LEAST_ONCE` call is redelivered, so Handlers must be idempotent), resume after a reconnect (running unary Handlers are not interrupted), drain.
- A process may be Caller and Responder at once with one `Client`.

## Testing

`ostrel-testkit` starts a complete in-process node (in-memory Backend, permissive auth, OS-picked loopback ports, optional manual clock). **It stays in the Ostrel repository and is not published to crates.io**, so a user project cannot depend on it by version. Options for a user project: run `ostrel dev` (the same single-process node: in-memory Backend, permissive auth, loopback only; `ostrel dev --data-bind HOST:PORT --control-bind HOST:PORT` choose the ports) as a child process or container, push the contract through the control port with `ostrel contract push --package <pkg> --server <control url> ...` (the CLI requires a non-empty `OSTREL_TOKEN` for any cluster check or push; a dev node has no login and gives every caller all roles, so a placeholder value is what the user sets there), point `OSTREL_ENDPOINT` at it with placeholder credentials (`Client::from_env` errors without an auth path: set `OSTREL_AUTH=client_secret`, `OSTREL_CLIENT_ID` and `OSTREL_CLIENT_SECRET` to placeholder values; the testkits do the same), and wait for the node's line `this node is ready` (a node serves its ports before it has loaded its contracts, so an answer from a port is not readiness). A git dependency on the testkit is possible but untested by the project here. The testkit's own shape, for reference:

```rust
let node = ostrel_testkit::Node::start().await?;
node.push("acme.orders.v1", ORDERS_DESCRIPTOR_SET).await?;       // the generated DESCRIPTOR_SET (&'static [u8])
let ostrel = node.client().await?;                               // client_as(ClientId) names another client
// register real Handlers with ostrel.serve(..).group(..).capacity(..) and make real calls; no sleeps, no Docker
node.shutdown().await?;
```

Await readiness through `Serve::ready()` rather than sleeping; assert on outcomes (`failure.code()`, `executed()`), not on timing.

## Notes

- Tracing: the SDK uses the OpenTelemetry API only; install your own tracer provider before connecting. Each call is an `ostrel.call {op}` span, each Handler runs under `ostrel.handle {op}`; payloads and tokens are never span attributes.
- The SDK never retries a call on its own beyond transparent re-attach and the proven-never-written resubmission; retries are contract policy.
