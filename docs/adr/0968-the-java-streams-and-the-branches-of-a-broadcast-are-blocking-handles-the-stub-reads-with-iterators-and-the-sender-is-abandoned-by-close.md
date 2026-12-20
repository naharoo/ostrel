# 0968. The Java streams and the branches of a Broadcast are blocking handles the stub reads with iterators, and a sender is abandoned by `close`

- Status: Accepted
- Date: 2026-12-20

Amends [0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md) and [0963](0963-the-java-runtime-surface-a-stub-calls-is-pinned-here-signature-by-signature.md) where they name the types without their members.

## Context

The generated stubs (`Feed`, `Notices`) call `ostrel.requestStream`, `streamRequest` (with an optional first item), `channel` (likewise), `branches` and `collect`, and return `ServerStream<Res>`, `ClientStream<Req, Res>`, `BidiStream<Req, Res>`, `Branches<Res>` and `Collected<Res>`. Their handlers take `Sender<Res>` and `Incoming<Req>`. No earlier decision gives these types a member, and the specification says only that Java streams are "`Iterator`/`Stream` with blocking pulls".

## Decision

All of them are final classes or interfaces of `io.github.naharoo.ostrel.sdk`, blocking, safe on virtual threads, with unchecked failures.

- `Sender<T>`: `void send(T item)`; blocks for credit; throws `SendException` (`kind()`: `LARGER_THAN_THE_WINDOW`, `CALL_ENDED`, `SENDER_CLOSED`, `INTERRUPTED`). A caller's stream implements it, and a handler's `out` will.
- `Incoming<T> extends Iterator<T>, AutoCloseable`: `hasNext()` blocks for the next item and answers `false` at the clean end; when the call ended in an error, `hasNext()` throws the `CallException` once and answers `false` after; `next()` throws `NoSuchElementException` at the end; `stream()` is the same as a `java.util.stream.Stream`; `close()` stops reading. An item that does not decode throws a `CallException` from `next()` (`INTERNAL`, `INVALID_RESPONSE`, executed `YES`) and the stream goes on. A caller's stream implements it, and a handler's `items` will.
- `ServerStream<Res> implements Incoming<Res>`: `callId()`, `cancel(String reason)`, and `close()`, which closes the stream.
- `ClientStream<Req, Res> implements Sender<Req>, AutoCloseable`: `callId()`, `halfClose()`, `response()` (blocks; the response or the `CallException`), `cancel(String)`, and `close()`, which **abandons the sender**: the Java word for what Rust does when the sender is dropped ([0969](0969-a-streaming-call-of-the-java-sdk-is-sent-once-read-by-a-thread-of-its-own-and-never-writes-an-item-twice.md)). `close()` leaves the call's response readable, so `try (var upload = client.sync()) { ...; upload.halfClose(); return upload.response(); }` neither cancels a finished call nor leaves an abandoned one running.
- `BidiStream<Req, Res> implements Sender<Req>, Incoming<Res>`: `callId()`, `halfClose()`, `cancel(String)`, and `close()` which abandons the sender and stops reading.
- `Branches<Res>`: `callId()`, `Optional<Branch<Res>> next()` (blocks; empty once the call is decided or cannot be followed), `collect()`, `cancel(String)`. `Branch<Res>`: `group()`, `response()` (the response, or the `CallException` the branch ended with), `failure()`. `Collected<Res>`: `response()` (the outcome of the call as a whole, or its `CallException`) and `branches()`, which is every branch the decision lists and is there even when the outcome is a failure.
- `Op` gains the factories `requestStream`, `streamRequest`, `channel` and `broadcast`, with the arguments of `unary` ([0963](0963-the-java-runtime-surface-a-stub-calls-is-pinned-here-signature-by-signature.md)), and remembers its pattern. An entry point of `Ostrel` called with an op of another pattern is refused as the options of an op are ([0966](0966-an-op-of-the-java-sdk-refuses-an-option-the-node-would-ignore-before-anything-is-sent.md)): `REJECTED`, `INVALID_ARGUMENT`, executed `NO`, nothing sent. `call`, `start` and `attach` take a unary or a broadcast op (a Broadcast waited on as one result); `requestStream`, `streamRequest`, `channel` and `branches` and `collect` take theirs.
- A stream-request or a channel is opened with no payload in its header; a first item is carried in the header as item 1.

## Consequences

The golden stubs' client halves compile against exactly this. The handler halves (`Ctx`, `Handlers`, `HandlerEntry`, `HandlerException`) and the use of `Sender` and `Incoming` by a handler come with the responder; the two interfaces are shaped now so that stage adds no member to them.

## Alternatives considered

A separate `Sender` object returned beside the stream, as Rust does, was rejected: the golden returns one object. A checked `SendException` was rejected: a handler lambda could not declare it.
