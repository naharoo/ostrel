# 0982. A Python stream opens on its first use, because the stub method that makes it cannot wait

- Status: Accepted
- Date: 2026-12-19

## Context

The Rust caller opens a streaming call in an `async fn`: `request_stream`, `stream_request` and `channel` return once
Ostrel accepted the call, or the failure it ended with before that. The generated Python stub (`FeedClient.watch`,
`sync`, `chat`) declares plain `def` methods that return the stream (`ServerStream[Resp]`, `ClientStream[Req, Resp]`,
`BidiStream[Req, Resp]`), because a stub method that must be awaited before its stream can be iterated would not read as
Python (`async for item in feed.watch(request)`). A plain `def` cannot wait for Ostrel to accept the call.

The four SDKs must be indistinguishable from outside, and the driver vocabulary says `open_stream` answers once the call
was accepted. A streaming call is sent once and never recovered.

## Decision

- `Ostrel.request_stream`, `stream_request` and `channel` are plain methods. They check everything that needs no network
  at once and raise it from the method: an op of another pattern is a `TypeError` (`request_stream takes a
  RequestStreamOp, not a StreamRequestOp`); a call no one can make (an invalid timeout, group, metadata name, user token
  or cancel-less key) and an `on_progress` observer, which a streaming call never reports to, are `CallFailed` `REJECTED`
  executed `NO`. Nothing is sent.
- The stream opens its call on its **first use**: iterating a stream, `send`, `close`, `completion`, `result`, `cancel`
  and `open()`. `open()` answers the call id once Ostrel accepted the call, so the conformance command `open_stream` is
  `await stream.open()`. A stream that was only made and closed never dials.
- The call is sent **once**. A call that fails to open raises its `CallFailed` from the first use, and every later use
  raises the same exception object again, but for iteration, which raises it once and then ends: the stream stays failed and is never submitted again, whatever its op's
  keying says.
- Two tasks that use a fresh stream together make one call: opening is serialised, the second waits for the first.
- `call_id` is a property that raises `StreamNotOpenError` before the stream opened; a stream closed before it opened
  raises `StreamClosedError` when asked to open and ends its iteration at once.
- The header carries the request of a request-stream as its payload, the `first` item of a stream-request or a channel
  as item 1 (which spends one item and its bytes of the grant, and numbers the next item 2), and no payload when there is
  no `first`.

## Consequences

- A caller sees an open failure at its first `async for`, `send` or `result()` and not at the line that made the stream.
  A caller that wants it earlier awaits `open()`.
- The streaming ops cannot report that the call is unavailable from the stub method itself; every other difference from
  the Rust surface is in how Python spells it.

## Alternatives considered

- Starting the open in a background task when the stream is made. It dials for a stream that may never be used, needs a
  running loop where the stub method is called, and leaves a failure nobody awaits.
- Making the stub methods `async def`. The stream would have to be awaited before it can be iterated, which no Python
  streaming client does, and the golden stubs already settled it.
