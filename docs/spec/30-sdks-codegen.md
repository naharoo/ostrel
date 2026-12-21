# 30. SDKs & codegen

## 30.1 Architecture

Each SDK has two layers:
1. **Runtime** (`ostrel-sdk` crate, `io.github.naharoo:ostrel-sdk` on Maven Central, `@naharoo/ostrel-sdk` on npm, `ostrel` on PyPI; the Java packages are `io.github.naharoo.ostrel.*`, [ADR 0905](../adr/0905-the-packages-of-the-sdks-are-io-github-naharoo-ostrel-sdk-naharoo-ostrel-sdk-ostrel-and-the-crate-ostrel-sdk-and-the-java-packages-are-io-github-naharoo-ostrel.md)): connection management to a gRPC listener (one HTTP/2 connection pool; one `Invoke` stream per call; one `Session` per process when serving), client auth and token refresh, transparent re-attach, Session protocol (registrations, credits, heartbeats, resume, re-auth, drain), stream credit management, tracing propagation, capability negotiation.
2. **Generated stubs** (from `protoc-gen-ostrel`): a typed **client** per service and a **handler interface** per service, typed declared-error unions per op, and the embedded canonical descriptor set.

## 30.2 Configuration (all SDKs)

| Setting | Env var | Default |
|---|---|---|
| endpoint | `OSTREL_ENDPOINT` | — (required), e.g. `http://ostrel.ostrel.svc:7700` |
| token endpoint | `OSTREL_TOKEN_ENDPOINT` | `<endpoint>/oauth2/token` |
| auth method | `OSTREL_AUTH` | `federation` if the assertion file exists, else error |
| federation assertion file | `OSTREL_CLIENT_ASSERTION_FILE` | `/var/run/secrets/ostrel/token` |
| client id | `OSTREL_CLIENT_ID` | optional for federation |
| client secret | `OSTREL_CLIENT_SECRET` | for `client_secret` |
| private key | `OSTREL_PRIVATE_KEY` (the private JWK) or `OSTREL_PRIVATE_KEY_FILE` (a file holding it) [SD name of the variable] (+ `OSTREL_KEY_ID`) | for `private_key_jwt`, which also needs the client id; the SDK signs a new assertion for every token request ([ADR 0584](../adr/0584-the-sdk-signs-a-private-key-jwt-assertion-for-every-token-request-with-a-jwk-read-when-the-client-is-configured.md)) |
| TLS | `OSTREL_TLS_CA_FILE` | system roots / plaintext inside the mesh |

Programmatic configuration overrides env vars.

## 30.3 Token management

Fetch a token at startup; refresh at 2/3 of its lifetime (federation: re-read the projected token file each time); push `ReAuth` on open Sessions after refresh; on `UNAUTHENTICATED` from an RPC start, refresh once and retry the RPC start once. A token response always carries `expires_in` (seconds, positive): the node sends it and an SDK refuses a response without it.

## 30.4 Reliability behaviour

- Reconnect with exponential backoff (100 ms → 10 s, full jitter).
- **Unary calls**: if the `Invoke` stream breaks (or `Moved` is received) after `Accepted`, the SDK attaches (`Attach`) on a new stream with the same call_id and the remaining time to the original deadline, transparently to the application. If it breaks before `Accepted` (or `Moved` is received before it): resubmit only if the call has an idempotency key (field or SDK-generated header key) — the resubmission attaches via dedup; otherwise surface an `UNAVAILABLE`-class error (`executed` unknown) [SD]. A call every sending of which was proven never written (the connection could not be made, or the node reset the stream `REFUSED_STREAM`), and none of which any node or proxy answered, is reported `UNAVAILABLE` with `executed` `NO` [SD] ([ADR 0924](../adr/0924-a-call-no-sending-of-which-reached-a-node-ends-unavailable-and-not-executed.md)). The contract marks a call resubmittable, and the generated stub marks only the call of an op whose delivery is `AT_LEAST_ONCE` and that has a key source: the dedup record of an `AT_MOST_ONCE` op is deleted when its call ends `RESPONDER_LOST`, `RESPONDER_FAILED`, a retryable `APP_ERROR`, `UNAVAILABLE` or `INTERNAL` ([§14.6](14-idempotency-dedup.md)), so a resubmission would be a second execution the caller never asked for, and the SDK never submits such a call again, whatever its key, except a request it proved never written (next sentence); the caller gets the interruption with `executed` unknown and may repeat it with the same key knowingly [SD]. A request the SDK can prove was never written (the connection could not be made, or the node reset its stream `REFUSED_STREAM`) is submitted once more on a connection of its own, in any delivery mode and with or without a key, within the call's own timeout. Such a request is not a submission a node could have read, so it does not count toward the four below, and the outcome of a submission is the outcome of its last sending: a submission is sent at most three times (once more on a connection of its own when proved never written, once more with a renewed token when the gateway refused its token `UNAUTHENTICATED`, the token being renewed at most once in a submission), so a keyed call reaches the network at most twelve times, of which at most four could have been read [SD]. A call is resubmitted only after a stream that closed before `Accepted`, an `UNAVAILABLE` rpc, or a `Moved`, at most four submissions in all, each only within the window of the smaller of the caller's timeout and 60 s from the first submission, which bounds every sending of it and also bounds the token fetch and the connect of a resubmission up to the write of its header; a stream that was silent before `Accepted` is not resubmitted, since the silence outlasts the window [SD].
- **Streams**: no transparent recovery; surface `STREAM_INTERRUPTED`.
- **Sessions**: reconnect and resume ([§18.2](18-responders.md)); keep running in-flight unary handlers; abort streaming handlers; re-send pending results (`ResultAck{retry:true}` handling).
- The SDK never retries calls on its own beyond the above; retries are Ostrel's job (policy-driven).

## 30.5 Caller API (normative shape; idiomatic per language)

Rust (the text of `crates/ostrel-sdk/examples/caller_api.rs`, which the build compiles):
```rust
let ostrel = Client::from_env().await?;
let orders = OrdersClient::new(&ostrel); // infallible: the op ids and content hash are checked when the generated code is compiled, and the runtime range it declares when it is built

// request-response
let res: Result<pb::CreateOrderResponse, CallError<OrdersCreateError>> = orders
    .create(request)
    .on_behalf_of(user_jwt)
    .timeout(Duration::from_secs(10)) // tighten only
    .metadata("x-ostrel-meta-region", "eu")
    .await;
match res {
    Ok(response) => tracing::info!("created {}", response.order_id),
    Err(CallError::App(declared)) => match declared.error() {
        // declared, typed: declared.message(), .is_retryable() and .executed() carry the rest
        OrdersCreateError::InsufficientStock(stock) => tracing::info!("short of {}", stock.sku),
        OrdersCreateError::OrderAlreadyExists(_) => tracing::info!("{}", declared.message()),
    },
    Err(CallError::Ostrel(failure)) => {
        if failure.code() == OutcomeCode::DeadlineExceeded {
            tracing::info!("too late: {:?}", failure.executed());
        } else {
            tracing::info!("ended {:?}", failure.code());
        }
    }
}

// long call with a handle
let handle = orders.create(order).start().await?; // returns after Accepted
tracing::info!("{}", handle.call_id());
let ended = handle.result().await; // typed as the awaited call is; or handle.cancel("user aborted").await, handle.detach()
tracing::info!("{ended:?}");
match orders.attach_create(call_id).await? {
    OrdersCreateAttachment::Running(joined) => joined.detach().await, // leaves the call running
    OrdersCreateAttachment::Ended(ended) => tracing::info!("{ended:?}"),
}

// broadcast
let notices = NoticesClient::new(&ostrel);
let branches = notices.announce(pb::Total::default()).branches().await?; // Stream<Item = NoticesAnnounceBranch>, one as each ends
tracing::info!("{}", branches.call_id());
let all = notices.announce(pb::Total::default()).collect().await?; // NoticesAnnounceCollected: outcome() and branches(); the error of a call decided without a response keeps its branches
tracing::info!("{} branches", all.branches().len());

// progress of any call
let res = orders
    .create(pb::CreateOrderRequest::default())
    .on_progress(|report| tracing::info!("{:?}", report.percent()))
    .await;
tracing::info!("{}", res.is_ok());

// request-stream: items arrive as the caller takes them, which is what grants the responder credit
let feed = FeedClient::new(&ostrel);
let mut events = feed.watch(watched).await?; // a Stream of Result<OrderEvent, CallError<_>>
while let Some(event) = std::future::poll_fn(|cx| Pin::new(&mut events).poll_next(cx)).await {
    tracing::info!("{}", event?.status);
}

// stream-request: send awaits credit; close half-closes; the response comes once the responder completes
let (mut tx, response) = feed.sync().open().await?;
tx.send(pb::OrderEvent::default()).await?;
tx.close()?;
tracing::info!("{} events", response.await?.events);

// channel: items both ways, the call ends when the responder completes
let (mut tx, mut rx) = feed.chat().open().await?;
tx.send(pb::OrderEvent::default()).await?;
tx.close()?;
while let Some(event) = std::future::poll_fn(|cx| Pin::new(&mut rx).poll_next(cx)).await {
    tracing::info!("{}", event?.status);
}
```

Java 21+: blocking API on virtual threads plus `CompletableFuture` variants (`createAsync`); streams as `Iterator`/`Stream` with blocking pulls; typed errors as sealed interfaces with records; `CallException` carrying the `Outcome`. No reactive framework dependency.

TypeScript (Node 22+): `await orders.create(req, { onBehalfOf, timeoutMs })`; returns a discriminated union or throws `OstrelCallError` [SD: returns `Result`-like union by default, `throwOnError` option, [ADR 0912](../adr/0912-the-typescript-caller-returns-the-declared-error-union-by-default-and-throws-only-when-asked.md)]; streams as `AsyncIterable`; `start()` returns a `CallHandle`.

Python 3.11+: asyncio API (`await orders.create(req, on_behalf_of=…)`), async iterators for streams, typed errors as exception subclasses per declared error; a thin sync wrapper (`ostrel.sync`) running an event loop in a background thread.

## 30.6 Generated client stubs

Generated clients build their op ids and content hashes with `ostrel_gateway_proto::op_id!` and `ostrel_gateway_proto::content_hash!` (Rust), which refuse an invalid literal at build time.

- Every call except a streaming op's has `on_progress(..)`, handing the responder's reports to the function given ([ADR 0153](../adr/0153-a-call-of-a-generated-client-hands-the-reports-of-its-responder-to-the-function-its-caller-gives.md)). A Broadcast op's call has `branches()` and `collect()` and no `.await` of its own ([ADR 0154](../adr/0154-a-broadcast-caller-reads-branches-as-a-stream-and-collects-the-decided-call-as-a-result-that-keeps-the-branches.md)).
- Every call that is neither a Broadcast nor a streaming op's has `start()`, which answers once Ostrel accepted the call with a handle typed as the awaited call is: `call_id()`, `result()`, `cancel(reason)` and `detach()`. The client has `attach_<op>(call_id)` for each such op, which answers with the handle of the running call or with how it had already ended; it is a method of the op, not a generic of the response type, because the errors an op declares belong to the op. [SD] Each `attach_<op>` names its op in the attach, so a node refuses a call of another op (`IDEMPOTENCY_CONFLICT` / `ATTACH_OP_MISMATCH`, `executed` `NO`, [§17.4](17-cancellation-detach-attach.md)) before any result of it reaches the stub, and the refusal is the failure the caller gets; the untyped `Client::attach` names none, and `Client::attach_expecting` names the op it is given.
- A streaming op has no `start()`, `attach_<op>`, `on_progress(..)` or idempotency key (a stream is never retried, deduplicated or re-attached), and a contract that gives one a key or a Broadcast dispatch is refused at generation. Its client method has the options of every call (`on_behalf_of`, `timeout`, `metadata`, `target_group`) and: a request-stream `watch(request)` is awaited for a typed `Stream` of `Result<Item, CallError<E>>`; a stream-request `sync()` and a channel `chat()` take an optional `.first(item)` (carried in the call's header) and `.open().await` for `(Sender, Response)` (a future of the typed response) or `(Sender, Stream)`; a `Sender` has `send(item)`, which waits for the credit the Responder grants, and `close()`, the half-close, and a `Sender` dropped unclosed cancels the call ([ADR 0253](../adr/0253-a-streaming-call-of-the-rust-caller-is-a-stream-of-items-and-a-sender-whose-send-awaits-credit-and-it-is-never-recovered.md), [ADR 0257](../adr/0257-the-generated-stubs-of-the-three-streaming-patterns-and-the-text-the-spec-shows-for-them.md)).
- One method per op; request-response methods return the typed response or `CallError<OpError>` where `OpError` is the union of declared errors.
- **Idempotency**: for `key_field` ops, the stub validates the field is present/non-empty before sending (local `INVALID_ARGUMENT` otherwise). For `key_header` ops with `AT_LEAST_ONCE`, the stub requires either an explicit `.idempotency_key(..)` or auto-generates a UUIDv4 per logical call (reused on SDK resubmission).
- `TARGETED` ops expose `.target_group(..)` (omitted when the op's policy defines `target`).
- Deprecated ops are annotated (`#[deprecated]`, `@Deprecated`, JSDoc `@deprecated`, `warnings.warn`).
- Each generated module embeds the canonical descriptor set and its hash ([§9.2](09-registry.md)) for responder registration, and declares its required runtime version range; the build of the generated code checks it against the runtime it links and fails on mismatch. [SD: in Java the check runs when a client or the handlers are built, in Python and TypeScript when the stub is imported, and in TypeScript also at `tsc`, [ADR 0953](../adr/0953-a-stub-generated-for-another-runtime-fails-at-the-first-point-its-language-binds-it-to-the-runtime.md)]

## 30.7 Responder API

Rust (the text of `crates/ostrel-sdk/examples/responder_api.rs`, which the build compiles):
```rust
struct MyQuotes {
    stock: Prices,
}

impl QuotesHandler for MyQuotes {
    async fn create(
        &self,
        ctx: Ctx,
        request: pb::Quote,
    ) -> Result<pb::QuoteResponse, HandlerError<QuotesCreateError>> {
        // ctx.call_id(), ctx.attempt(), ctx.idempotency_key(), ctx.deadline(),
        // ctx.client(), ctx.user(), ctx.tenant(), ctx.metadata(), ctx.forwarded_token(),
        // ctx.attempt_deadline(), ctx.declared_errors()
        tracing::info!("attempt {:?} of {}", ctx.attempt(), ctx.call_id());
        let available = self.stock.available().await?;
        if request.line.is_some_and(|line| line.quantity > available) {
            return Err(
                QuotesCreateError::InsufficientStock(pb::InsufficientStock::default()).into(),
            );
        }
        Ok(pb::QuoteResponse::default())
    }

    async fn price(
        &self,
        ctx: Ctx,
        _line: pb::quote::Line,
    ) -> Result<pb::QuoteResponse, HandlerError<QuotesPriceError>> {
        for step in 0..10u8 {
            if ctx.is_cancelled() {
                return Err(ctx.cancelled_error()); // reports CANCELLED when the node asked for the cancel
            }
            ctx.progress(Some(step * 10), "pricing"); // counts for progress_interval
            self.stock.available().await?;
        }
        Ok(pb::QuoteResponse::default())
    }
}

// streaming handlers: each pattern has the signature of its shape
struct MyFeed {
    feed: Feed,
}

impl FeedHandler for MyFeed {
    async fn watch(
        &self,
        ctx: Ctx,
        request: pb::CancelOrderRequest,
        out: Sender<pb::OrderEvent>,
    ) -> Result<(), HandlerError<FeedWatchError>> {
        tracing::info!("watching {} for {}", request.order_id, ctx.call_id());
        while let Some(event) = self.feed.next().await {
            out.send(event).await?; // send awaits credits
        }
        Ok(())
    }

    async fn sync(
        &self,
        _ctx: Ctx,
        mut items: Incoming<pb::OrderEvent>,
    ) -> Result<pb::Digest, HandlerError<FeedSyncError>> {
        let mut events = 0;
        while let Some(item) = items.next().await {
            item?; // taking an item grants the caller credit for the next
            events += 1;
        }
        Ok(pb::Digest { events }) // the stream ends when the caller half-closes
    }

    async fn chat(
        &self,
        _ctx: Ctx,
        mut items: Incoming<pb::OrderEvent>,
        out: Sender<pb::OrderEvent>,
    ) -> Result<(), HandlerError<FeedChatError>> {
        while let Some(item) = items.next().await {
            out.send(item?).await?;
        }
        Ok(())
    }
}

ostrel
    .serve(
        MyQuotes {
            stock: Prices { stock: 8 },
        }
        .handlers(),
    )
    .group("billing")
    .only(&[Quotes::CREATE, Quotes::PRICE]) // optional subset
    .capacity(8)
    .drain_timeout(Duration::from_secs(60))
    .label("zone", "eu-west-1a")
    .and_serve(MyFeed { feed: Feed }.handlers())
    .group("billing")
    .capacity(8)
    .run()
    .await?;
```


- Errors: returning a declared error → `APP_ERROR`; `.retryable()` on the error value marks it retryable and `.with_message(..)` carries a message the caller reads; panics/exceptions/undeclared errors → `RESPONDER_FAILED` (stack trace logged locally, sanitized detail sent).
- Cancellation: `ctx.cancelled()` (future/token/`CancellationToken`/`AbortSignal`/`asyncio.Event`) fires on `CancelInvocation`, `StreamEnd`, deadline, or `GONE`. A handler that stops returns `ctx.cancelled_error()`: sent as a cancel ack when the node asked for the cancel (before or after the handler returned), held when only the runtime stopped the handler for the deadline (the attempt stays in flight, its lease renewed and its capacity slot kept, until the node asks it to stop, when the ack is sent, or says it is gone, when it is dropped; the node's own deadline ends the call `DEADLINE_EXCEEDED`), and sent as it is when nothing stopped the attempt (the node ends that call `RESPONDER_FAILED/UNREQUESTED_CANCEL`) [SD].
- Heartbeats are automatic; `ctx.progress` is explicit and has no result: a report the node would refuse (a percentage over 100, a message over 256 characters) is dropped, and the first of an invocation is logged [SD]. In Rust a handler returns with `?` on the errors of its own work, which end the call `RESPONDER_FAILED`; the op's declared error is built from a value of its union with `.into()` or `?`, and no other error becomes one. `ostrel.serve(MyQuotes { .. }.handlers())` takes the result of making the handlers, and `run` answers the error of the making.
- A program that serves several contracts declares one registration per contract on the same builder (`.and_serve(handlers)`); the settings that follow narrow that registration, and all of them share the one Session [SD].
- A responder routes an invocation by the `reg_id` it names, so one op may be served by two registrations of one program (two groups, or two capacities); an invocation whose `reg_id` the responder does not hold, or that is no id, fails that attempt `RESPONDER_FAILED` and leaves the Session open [SD].
- `Serve::ready()` gives a signal the program awaits (`ready.wait().await`) while the responder runs: it completes once the node accepted every registration, and fails with the error that ended the responder when it ended first, among them the node's refusal of a registration [SD].
- Java handlers run on virtual threads; TS handlers are async functions; Python handlers are coroutines.

## 30.8 Codegen plugin (`protoc-gen-ostrel`)

- Invocation: `ostrel` binary via symlink `protoc-gen-ostrel` ([§5.1](05-binary-subcommands.md)). Usable from `protoc` (`--ostrel_out=lang=java:gen/`) and `buf generate` (plugin `local: protoc-gen-ostrel`, `opt: [lang=ts]`).
- Parameters: `lang=rust|java|ts|python` (required); `rust_messages_path=crate::pb` (Rust: where prost types live); `java_package` override; `ts_import_extension=.js|none`; `python_package`.
  - [SD] A parameter of another language is refused. `rust_messages_path` is required for Rust; `java_package` is the package of the stubs, defaulting to the `java_package` option of the contract's first file and required where that is unset; `ts_import_extension` defaults to `.js`; `python_package` is an optional root prefix of the `_pb2` modules, which are named from the paths of their proto files ([ADR 0950](../adr/0950-the-plugin-generates-java-typescript-and-python-each-invocation-takes-the-parameters-of-its-own-language-and-the-ones-with-no-sane-default-are-required.md)).
- Message types are generated by each language's standard generator, which the user runs alongside: Rust `prost` (prost-build), Java `protobuf-java`, TypeScript `@bufbuild/protobuf` (protobuf-es v2) [SD], Python official `protobuf` (+ `.pyi`). Ostrel stubs import those types.
- Rust users may alternatively generate stubs in `build.rs` via the `ostrel-codegen` library hooked into `prost_build::Config::service_generator`.
  - [SD] The hook is `StubServiceGenerator`, configured with the encoded descriptor set; it appends one stub per package that declares an op to the module `prost` writes, and a contract it cannot write becomes a `compile_error!` ([ADR 0957](../adr/0957-the-prost-build-hook-appends-the-stub-of-each-package-with-an-op-to-its-module-and-reports-a-contract-it-cannot-write-as-a-compile-error.md)).
  - [SD] The plugin refuses, for every language and in every syntax, a contract with two fields of one message whose camel-case names are the same although `protoc` accepts it (`v2key` with `v2_key`, `order_id` with `orderID`, `foo` with `Foo`): `the request's files do not link: camel-case name of field 'v2key' conflicts with field 'v2_key'`. The camel-case name is protobuf's own: the underscores dropped and the rest compared without case, which the descriptor pool enforces for proto3 and the plugin for every syntax. Where the names collide in the generated accessors `protoc` tells them apart by appending the field number (`getV2Key1`, `getV2Key2`), which a stub cannot name, and code that does not compile is worse than a refused contract; renaming one field is wire-compatible ([ADR 0954](../adr/0954-a-name-the-java-typescript-and-python-emitters-cannot-write-legally-is-refused-and-never-changed.md), [ADR 1029](../adr/1029-the-camel-case-clash-of-two-fields-is-refused-in-every-syntax-and-the-java-outer-class-is-renamed-by-a-nested-type-of-the-file-s-name.md)).
- Output per service: client stub, handler interface/trait, declared error unions, op constants, embedded descriptor set + hash, runtime version requirement.
  - [SD] In Java, TypeScript and Python a stub is declarative: each op is a value the language's runtime calls and serves, so a protocol behaviour is the runtime's and not the generated code's ([ADR 0952](../adr/0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md)). A Java stub names the messages by the classes protoc gives them and is one class per service beside a descriptor class ([ADR 0951](../adr/0951-a-java-stub-names-the-messages-by-the-classes-protoc-gives-them-and-lives-in-one-class-per-service-beside-the-class-that-carries-the-descriptor-set.md)). A name a language cannot write legally is refused, not changed ([ADR 0954](../adr/0954-a-name-the-java-typescript-and-python-emitters-cannot-write-legally-is-refused-and-never-changed.md)).
- The plugin computes the canonical descriptor set from `CodeGeneratorRequest.proto_file` (source info stripped, json_name normalized) exactly as the registry does ([§9.2](09-registry.md)).

## 30.9 Versioning & compatibility

- Ostrel binary and all SDKs share one semver version line, the workspace version; a script fails when an SDK manifest differs ([ADR 0913](../adr/0913-the-sdks-share-one-version-line-taken-from-the-workspace-version-and-a-script-checks-every-manifest.md)).
- Gateway protocol: `ostrel.gateway.v1`; only compatible changes within v1; a breaking change introduces `ostrel.gateway.v2` served side by side during a deprecation period.
- **Runtime floors**: Java 21, Node 22 and Python 3.11, each tested at its floor by the continuous integration ([ADR 0906](../adr/0906-the-runtime-floors-are-java-21-node-22-and-python-3-11-and-the-continuous-integration-tests-each-floor.md)).
- **Capability negotiation**: `Hello.capabilities` / `Welcome.capabilities`, and the `ostrel-sdk` / `ostrel-capabilities` metadata headers on every RPC ([§23.1](23-edge-grpc.md)), list optional features; a feature is used only if both sides list it. v1 capability names: `resume`, `progress`, `broadcast`, `streams`, `cancel_by_key`, `moved`, `attach`, `drain_ack`. Only `streams` is gated on the node: a caller that does not list it is refused a streaming op, a responder that does not list it is refused the registration of one, and every other frame and op is served whatever is listed; a node lists `streams` in `Welcome.capabilities` once it serves streaming calls. Older SDKs keep working without newer features. The capabilities each rpc lists are the same in every SDK, and an SDK lists a capability if and only if it handles every frame the capability enables ([ADR 0917](../adr/0917-the-capabilities-an-sdk-lists-per-rpc-are-normative-and-an-sdk-that-lists-one-handles-its-frames.md)):

| Rpc | `ostrel-capabilities` |
|---|---|
| `Invoke` of a call read for one result, `Attach`, `Cancel`, `GetCall` | `attach,cancel_by_key,moved,progress` |
| `Invoke` or `Attach` of a handle that follows a Broadcast's branches | `attach,broadcast,cancel_by_key,moved,progress` |
| `Invoke` of a streaming call | `streams` |
| the Session rpc, and `Hello.capabilities` | `drain_ack,progress,resume,streams` |

The `ostrel-sdk` metadata and the `Hello` name the same SDK and version in every SDK ([ADR 0918](../adr/0918-the-sdk-name-and-version-of-the-header-and-of-the-hello-agree-in-every-sdk-and-a-harness-scenario-pins-it.md)); the names are `ostrel-rust`, `ostrel-java`, `ostrel-ts` and `ostrel-python`.
- **Support window**: an Ostrel release with minor `M` (same major) treats SDK minors `≥ M−4` as `SUPPORTED`; `M−6 ≤ minor < M−4` as `DEPRECATED` (works, `Welcome.sdk_status = DEPRECATED`, logged, shown in UI) [SD tiering]; older as unsupported → rejected with `REJECTED/SDK_UNSUPPORTED`. SDK versions per client are visible in the Control plane (registrations list, nodes' connection stats).
- Generated code declares its required runtime range and fails fast on mismatch.

## 30.10 Test kits

- Rust: `ostrel-testkit` starts an in-process node with the in-memory backend (`ostrel dev` equivalent), permissive auth, and a manual clock option (the tokens it lets in are checked against that injected clock, not the wall clock [SD]); helpers to register handlers and assert calls. It links the whole node and stays in the repository, unpublished ([ADR 0908](../adr/0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md)).
- Java/TS/Python: test kits start the `ostrel` container (`ostrel dev`) through the container mechanism of their language — Testcontainers in Java ([ADR 1053](../adr/1053-the-java-test-kit-starts-a-node-through-testcontainers-or-a-binary-on-port-zero-and-pushes-contracts-as-json-to-the-control-port.md)) and Python ([ADR 0988](../adr/0988-the-python-test-kit-starts-a-node-behind-one-small-interface-a-binary-on-port-zero-or-an-image-on-the-two-fixed-ports-and-pushes-contracts-as-json-to-the-control-port.md)), the `docker` command line in TypeScript ([ADR 1018](../adr/1018-the-typescript-test-kit-starts-the-node-itself-from-ostrel-bin-or-by-the-docker-command-line-and-is-ready-when-the-control-port-answers.md)) — (or a local binary if `OSTREL_BIN` is set; a container image other than the released one if `OSTREL_IMAGE` is set, and otherwise `ghcr.io/naharoo/ostrel:<the SDK's version>`, [ADR 0903](../adr/0903-a-test-kit-takes-its-node-from-ostrel-image-or-ostrel-bin-and-the-released-image-is-tested-after-the-tag.md)), publish the data port with `--data-bind` and the control port with `--control-bind` ([§5.2](05-binary-subcommands.md)), push contracts from the generated descriptor sets through the control port, and expose a configured client. A kit takes the node as ready when it prints `this node is ready`, and never earlier [SD]: a node serves its ports before it has loaded its contracts, so an answer from an endpoint is not readiness ([ADR 1054](../adr/1054-a-test-kit-takes-a-node-as-ready-at-the-line-the-node-prints-and-not-at-an-answer-from-its-control-port.md)). The Python kit is the `testkit` extra of `ostrel` ([ADR 0915](../adr/0915-the-python-test-kit-is-the-testkit-extra-of-the-ostrel-package.md)).
- Four SDK runtimes are published (Rust, Java, TypeScript, Python) and three container-based test kits (Java, TypeScript, Python).
