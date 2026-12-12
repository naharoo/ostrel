# 0257. The generated stubs of the three streaming patterns, and the text the spec shows for them

- Status: Accepted
- Date: 2026-12-12

## Context

`ostrel-codegen` refuses an op whose exchange pattern is not request-response ([ADR 0253](0253-a-streaming-call-of-the-rust-caller-is-a-stream-of-items-and-a-sender-whose-send-awaits-credit-and-it-is-never-recovered.md) and [0255](0255-a-streaming-handler-reads-its-items-from-an-incoming-stream-and-writes-them-to-a-sender-that-waits-for-credit.md) give the runtime). The spec's streaming blocks ([§30.5](../spec/30-sdks-codegen.md), [§30.7](../spec/30-sdks-codegen.md)) are `[SD]` and uncompiled; the milestone requires them to be the text of files the build compiles, and says that where the real API must differ the spec changes in the same commit and the pull request lists it.

## Decision

1. **Client stubs, one method per op as for request-response.** A request-stream `watch` is `feed.watch(request)`, a call with the options of every call (`on_behalf_of`, `timeout`, `metadata`, `target_group`) whose `.await` answers `Result<FeedWatchStream, CallError<FeedWatchError>>`; `FeedWatchStream` is an `ostrel_sdk::Stream` of `Result<Item, CallError<..>>` with `call_id()` and `cancel(reason)`. A stream-request `sync` and a channel `chat` are `feed.sync()` and `feed.chat()`, the same options and `.first(item)` for an item carried in the header, and `.open().await` answers `Result<(FeedSyncSender, FeedSyncResponse), CallError<..>>` (a stream-request: the response is a future of the typed response) or `Result<(FeedChatSender, FeedChatStream), ..>` (a channel). A sender has `call_id()`, `send(item)` and `close()`. The example contract of the repository declares these three ops in a service `Feed` of its own, not in `Orders`, so that the handlers of `Orders` written before streams do not gain methods.
2. **Streaming ops have no `start()`, no `attach_<op>`, no `on_progress` and no idempotency key**: they are `AT_MOST_ONCE`, never re-attached and never resubmitted ([§16.1](../spec/16-streaming.md)). A contract whose streaming op declares an idempotency key or a Broadcast dispatch is refused at generation with `StreamingOpOption`.
3. **Handler trait methods** have the signatures of [ADR 0255](0255-a-streaming-handler-reads-its-items-from-an-incoming-stream-and-writes-them-to-a-sender-that-waits-for-credit.md) decision 1, with `ostrel_sdk::Incoming<pb::In>` and `ostrel_sdk::Sender<pb::Out>` named in full. `.handlers()` builds each with `Handler::for_request_stream`, `for_stream_request` or `for_channel`; its dispatcher decodes a request-stream's request, wraps the byte ends with `RawIncoming::decoding` and `RawSender::encoding` over prost, and encodes the response of a stream-request; `Ok(())` of the others is `OK` with no payload.
4. **The runtime range needs no change.** It is declared once per generated module as the caret of the SDK's own version (`^` + the version of the line), which the streaming entry points are part of, so a module with streaming ops and one without declare the same range.
5. **The spec text.** §30.5's streaming block is replaced by the compiled lines of `caller_api.rs`, and §30.7's by the compiled handler of `responder_api.rs`; the `[SD]` sentences that said the blocks were not compiled go. Where the compiled text differs from the sketch (`tx: Sink<Item>` becomes `send`/`close`; `rx` is typed by pattern; the example service is `feed`), the change is listed for the pull request.

## Consequences

- The example contract of the testkit gains the service `Feed`, so the stubs are compiled against the SDK as every shape is.
