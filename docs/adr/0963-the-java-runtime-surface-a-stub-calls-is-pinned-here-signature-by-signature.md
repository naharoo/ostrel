# 0963. The Java runtime surface a stub calls is pinned here, signature by signature

- Status: Amended by [0964](0964-the-java-runtime-follows-the-codegen-contract-where-it-and-the-first-surface-differ-and-the-gateway-proto-is-copied-as-it-is.md)
- Date: 2026-12-19

## Context

[0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md) names the runtime types a Java stub uses but not their signatures; the generated stubs imply some. This decision pins them, so the emitter and the SDK are reviewed against one text. Package `io.github.naharoo.ostrel.sdk`. Status of each: **built** (in the SDK, tested) or **specified** (pinned, built with the caller).

## Decision

**Binding to the runtime (built).** `Runtime.require(String range)` throws `RuntimeVersionException` (unchecked) when the range is not a caret range of three numbers with an optional pre-release or does not admit `Runtime.version()`. Caret and pre-release rules follow Cargo's, ported from the Rust SDK. The stub calls it when a `Client` is constructed and when `Handler.handlers()` is called.

**The op value (specified).**
- `Op<Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>`
- `static <Req, Res, E extends DeclaredReply> Op<Req, Res, E> unary(String id, String contentHash, String requestTypeName, Parser<Req> request, Parser<Res> response, ErrorDecoder<E> errors)` and the same arguments for the streaming factories
- modifiers, each returning the `Op`: `atLeastOnce()`, `keyedByRequest()`, `keyField(String path, Predicate<Req> missing)`, `targetsGroup()`, `deprecated()`.

`keyField` is the **key-field seam**: the runtime never reads a request accessor; the stub passes a predicate answering whether the key field is absent, so a change to how protoc names accessors changes the stub and nothing in the SDK.

**Declared errors (specified).**
- `interface DeclaredReply { String typeName(); byte[] payload(); }`
- `@FunctionalInterface interface ErrorDecoder<E extends DeclaredReply> { Optional<E> decode(String typeName, byte[] payload) throws InvalidProtocolBufferException; }`
- `CallException` is unchecked (a stub's `call` declares no exception) and has `<E extends DeclaredReply> Optional<E> declared(ErrorDecoder<E> decoder)`, which returns empty when the reply is no declared error or names a type the decoder does not know, and `CallId callId()`.

**The option carrier (specified).** `CallOptions` is immutable, `CallOptions.none()` is the empty carrier, and `timeout(Duration)`, `onBehalfOf(String)`, `targetGroup(String)`, `idempotencyKey(String)` and `metadata(String, String)` each return a new carrier. A timeout must be above nothing, a metadata name lowercase of `[a-z0-9_.-]` and not reserved, a user token non-empty without whitespace. Which options an op accepts is decided where `Op.targetsGroup()` is read, in one place.

**The caller (specified).** `Ostrel` is the client entry point, built from a `Config`: `<Req, Res, E extends DeclaredReply> Res call(Op<Req, Res, E>, Req, CallOptions)` (blocking, safe on virtual threads), `CompletableFuture<Res> callAsync(...)`, `CallHandle<Res> start(...)`, `Attachment<Res> attach(Op<Req, Res, E>, CallId)` and `close()`. `CallId` is an opaque value type with `String value()`. `CallHandle<Res>` has `callId()`, `Res result()`, `CompletableFuture<Res> resultAsync()` and `cancel(String reason)`; `Attachment<Res>` has `Res result()`.

**Responder side (specified, not yet pinned).** `Handler` methods declare `throws HandlerException`, which is therefore checked; `Ctx`, `Handlers.forContract` and `HandlerEntry` follow 0952 and are signed when the responder lands.

## Consequences

The golden stubs compile against exactly this surface. Where the stubs imply something no earlier decision pinned, it is recorded above: the option carrier's members, that `CallException` is unchecked, that `call` blocks, and the key-field seam as a predicate. A policy that distinguishes ops by the options they accept is deliberately not decided here.
