# 0991. The response of a Python stream-request can be awaited more than once, because Python cannot move it away

- Status: Accepted
- Date: 2026-12-20

## Context

In Rust the response of a stream-request is a `ResponseWait` future. Awaiting it moves it, so it is consumed once and a
second await does not compile; there is no runtime check and no error value for it. Python has no move: `completion()` on
a `ClientStream` is a method, and nothing stops a second call.

A runtime raise on the second call would be an emulation Rust does not have. It would also break a caller that gives up
waiting with `asyncio.wait_for` and asks again: the wait is shielded so that a cancelled waiter does not cancel the call.

## Decision

- `ClientStream.completion()` and `result()` may be awaited any number of times, sequentially or at once. Every await
  returns the same `Completion`, and `result()` raises the same exception each time. None of them hangs or raises
  because an earlier one ran.
- This is a declared difference from the Rust SDK, which consumes the wait once. It is pinned by
  `test_the_response_of_a_stream_request_can_be_awaited_more_than_once`.

## What would change it

A maintainer decision that every SDK fails a second await at runtime. TypeScript and Java cannot move a promise or a
future either, so a runtime check would have to be added to each of them and to the conformance vocabulary.
