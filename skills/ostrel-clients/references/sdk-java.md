# Java SDK

Java 21 or later; blocking API on virtual threads plus `CompletableFuture` variants; no reactive framework. The four SDK references are parallel: install, connect, call, serve, test. The generated stub is the best documentation of the exact types of your contract: read the generated `Orders.java` (one class per service). For the normative shape fetch `docs/spec/30-sdks-codegen.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [Install](#install)
- [Connect and configuration](#connect-and-configuration)
- [Calling ops](#calling-ops)
- [Serving ops](#serving-ops)
- [Testing](#testing)
- [Notes](#notes)

## Install

```kotlin
// build.gradle.kts
dependencies {
    implementation("io.github.naharoo:ostrel-sdk:<the version matching the gateway>")
    implementation("com.google.protobuf:protobuf-java:<your protobuf version>")
    testImplementation("io.github.naharoo:ostrel-testkit:<same version>")
}
```

Packages are `io.github.naharoo.ostrel.sdk` (runtime) and `io.github.naharoo.ostrel.testkit`. Generate messages with `protoc --java_out` and stubs with `--ostrel_out=lang=java,java_package=...` (`references/codegen.md`); wire both into a Gradle task that runs before `compileJava`. A stub generated for another runtime range fails when a client or the Handlers are built.

## Connect and configuration

```java
import io.github.naharoo.ostrel.sdk.Ostrel;

try (Ostrel ostrel = Ostrel.fromEnvironment()) {      // OSTREL_ENDPOINT + credentials; fetches the first token
    Orders.Client orders = new Orders.Client(ostrel); // generated
}
```

Also `Ostrel.connect(Config)`; `Config.fromEnvironment()`; programmatic settings through `Settings.builder()` (`endpoint`, `tokenEndpoint`, `auth`, `clientAssertionFile`, `clientId`, `clientSecret`, `privateKey`, `privateKeyFile`, `keyId`, `certificateAuthority`, `bounds`) then `.build().resolve(environment)`, which win over the environment. Tokens refresh automatically (two thirds of the lifetime; federation re-reads the assertion file).

The environment variables are the same in every SDK:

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

```java
CallOptions options = CallOptions.builder()
    .timeout(Duration.ofSeconds(10))        // tighten only
    .onBehalfOf(userJwt)                    // end-user identity
    .idempotencyKey("o-42")                 // key_header ops
    .targetGroup("billing-eu")              // TARGETED ops only
    .metadata("x-ostrel-meta-region", "eu")
    .onProgress(report -> log.info("{}", report))
    .build();

try {
    CreateOrderResponse res = orders.create(request, options);          // blocks the virtual thread
    CompletableFuture<CreateOrderResponse> f = orders.createAsync(request, options);
} catch (CallException e) {
    // typed declared error, if the op declares any: Optional<Orders.CreateError>
    Optional<Orders.CreateError> declared = Orders.CreateError.of(e);
    declared.ifPresent(err -> {
        switch (err) {
            case Orders.CreateError.InsufficientStock stock -> log.info("short of {}", stock.error().getSku());
            case Orders.CreateError.OrderAlreadyExists exists -> log.info("duplicate {}", e.detail());
        }
    });
    // otherwise an Ostrel failure: e.code(), e.executed(), e.rejectReason(), e.detail(), e.attempts(), e.retryAfter(), e.isRetryable(), e.callId()
}
```

`CallException` is unchecked and carries the `Outcome`; `executed()` is `YES`, `NO` or `UNKNOWN` (whether repeating is safe). A `key_field` op's stub refuses locally a request whose key field is empty.

Long calls: `CallHandle<R> handle = orders.startCreate(request[, options]);` (`callId()`, a result accessor, `cancel(reason)`, `detach()`; see the generated handle) and `Attachment<R> a = orders.attachCreate(callId)`; `ostrel.cancel(callId, reason)` and `ostrel.status(callId)` are untyped. Broadcast ops have no plain call (each Broadcast method has a `CallOptions` overload, `announceBranches(request, options)` and `announceCollect(request, options)`): `Branches<R> b = notices.announceBranches(request)` (read branches as they end) and `Collected<R> c = notices.announceCollect(request)` (the decided call with its branches). `Branches<R>` offers `callId()`, `next()` (an `Optional<Branch<R>>`, empty once the call is decided), `collect()` (a `Collected<R>`) and `cancel(reason)`; `Collected<R>` offers `response()` (the response the collect rule chose; throws `CallException` if the call ended without one, for example `INCOMPLETE`) and `branches()` (a `List<Branch<R>>` holding every branch the decision lists, in dispatch order); `Branch<R>` offers `group()` and `response()` (throws `CallException` if that branch ended without one). Streams: `feed.watch(request)` returns a `ServerStream<Item>` (blocking pulls: an `Iterator<Item>` and `AutoCloseable`, so loop with `while (stream.hasNext()) { var item = stream.next(); … }` inside try-with-resources; it is not `Iterable`, so a for-each does not compile), `feed.sync()` a `ClientStream<Item, Response>`, `feed.chat()` a `BidiStream<Item, Item>`, each with `(CallOptions[, first])` overloads. Streams never retry and are never recovered (`STREAM_INTERRUPTED`).

## Serving ops

Implement the generated `Handler` interface; Handlers run on virtual threads:

```java
final class MyOrders implements Orders.Handler {
    @Override
    public CreateOrderResponse create(Ctx ctx, CreateOrderRequest request) throws HandlerException {
        if (store.exists(request.getOrderId())) {
            throw HandlerException.declared(new Orders.CreateError.OrderAlreadyExists(
                OrderAlreadyExists.newBuilder().setOrderId(request.getOrderId()).build()));
        }
        return CreateOrderResponse.newBuilder().setOrderId(store.insert(request)).build();
    }

    @Override
    public ExportResponse export(Ctx ctx, ExportRequest request) throws HandlerException {
        for (var chunk : store.chunks(request)) {
            if (ctx.isCancelled()) throw ctx.cancelledError();
            store.export(chunk);
            ctx.progress(50, "exporting");
        }
        return ExportResponse.getDefaultInstance();
    }
}

ostrel.serve(new MyOrders().handlers())
    .group("billing")
    .only(Orders.CREATE, Orders.EXPORT)       // optional subset
    .capacity(8)
    .drainTimeout(Duration.ofSeconds(60))
    .label("zone", "eu-west-1a")
    .run();                                   // blocks; start() returns the running Responder instead
```

- `HandlerException.declared(reply)` ends the call `APP_ERROR` (typed to the Caller); chain `.retryable()` (vouches nothing was committed) and `.withMessage(..)`. Any other exception ends the attempt `RESPONDER_FAILED` (logged locally; a sanitized detail is sent). `HandlerException.undeclared(..)` and `cancelled()` also exist.
- `Ctx`: `callId()`, `branch()`, `attempt()`, `op()`, `idempotencyKey()` (Optional), `deadline()`, `attemptDeadline()`, `declaredErrors()`, `client()`, `user()` (Optional), `tenant()`, `metadata()`, `forwardedToken()` (Optional), `trace()`, `isCancelled()`, `cancellation()`, `awaitCancelled()` / `awaitCancelled(Duration)`, `cancelledError()`, `progress(int percent, String message)` and `progress(String)`.
- `.andServe(otherHandlers)` serves another contract on the same Session; `.responderLabel(..)` labels the Responder itself. Group, capacity, drain and lifecycle behave as in `sdk-rust.md`: the Handler's `drainTimeout` must fit the platform's termination grace; because an `AT_LEAST_ONCE` call can be redelivered, Handlers of such ops must be idempotent.
- Streaming Handlers have signatures of their shape (`Sender`/`Incoming` types in the generated interface).

## Testing

`ostrel-testkit` starts a real node (`ostrel dev`) in a container through Testcontainers, or a local binary:

- Needs Docker reachable for Testcontainers, **or** `OSTREL_BIN` naming an `ostrel` binary. `OSTREL_IMAGE` selects an image other than the released one (default `ghcr.io/naharoo/ostrel:<the SDK's version>`). The kit publishes the data and control ports, takes the node as ready only when it prints `this node is ready`, and pushes contracts through the control port.

```java
@Test
void createWithNoResponderEndsNoResponders() {
    try (OstrelNode node = OstrelNode.start()) {
        node.push(new Contract("acme.orders.v1", AcmeOrdersV1Descriptor.descriptorSet()));
        try (Ostrel ostrel = node.connect()) {
            var orders = new Orders.Client(ostrel);
            var thrown = assertThrows(CallException.class, () -> orders.create(request("o-1")));
            assertEquals(OutcomeCode.NO_RESPONDERS, thrown.code());
            assertEquals(Executed.NO, thrown.executed());
        }
    }
}
```

`node.config()` / `node.config("client-id")` give the `Config` the kit's clients use; `node.stop()` or try-with-resources stops it. To test a Responder, connect, then `ostrel.serve(handlers).group("g").capacity(4).start()` and call it from a second `Ostrel`. Start one node per test class rather than per test when startup cost matters; never `sleep` for readiness.

## Notes

- Generated messages are protoc's own (`OrdersOuterClass.CreateOrderRequest` for a file `orders.proto`), referenced by the stubs by those names.
- Tracing uses the OpenTelemetry API only; install your own provider before connecting.
