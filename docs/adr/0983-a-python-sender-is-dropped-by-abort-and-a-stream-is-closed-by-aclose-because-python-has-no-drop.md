# 0983. A Python sender is dropped by `abort` and a stream is closed by `aclose`, because Python has no drop

- Status: Accepted
- Date: 2026-12-19

## Context

In Rust, dropping an `ItemSender` that was not closed writes a `Cancel` frame on `up` with the reason `the sender was
dropped before it was closed`, and dropping the `ItemStream` or the `ResponseWait` closes the call stream and writes no
detach and no cancel. A dropped sender does not stop the stream or the response from being read: they go on to read how
the call ended. Python has no deterministic drop: a finaliser may run late, in another task or never, and cannot await.
The conformance command `drop_sender` must be expressible: it drops the sender without closing it.

The Rust writes are synchronous pushes on an unbounded channel that a task drains in order; what the channel holds is
bounded by the grant, since a frame is written only for an item the node was allowed to send or one the caller took.

## Decision

- `abort()` on a `ClientStream` or a `BidiStream` is the drop of the sender: it is **synchronous**, writes the `Cancel`
  frame with the reason above unless the sender was closed or the call already ended, marks the sender done, and leaves
  the stream open to read how the call ended. A send waiting for credit is woken and fails with `SenderClosed`; a closed
  or aborted sender never writes another item. `abort()` on a stream that never opened closes it unopened.
- `aclose()` is the drop of the stream and the response: it aborts a sender that was not closed, writes what the sender
  queued, then closes the call stream and the connection it owns, and writes no detach. Iteration ends and
  `result()` raises the call lost; `aclose()` is idempotent, and a stream is an async context manager that closes on exit.
- Every frame of the caller (`Item`, `Credits`, `HalfClose`, `Cancel`) is queued synchronously in the order it was
  decided and written by one task, so `close()` and `abort()` need no write and the order of the frames is the order of
  the calls. A write that fails to reach the stream ends that task; the stream read fails the call the same way, and a
  later send raises `CallEnded`.
- Sends of one stream are serialised: a send holds the stream's sending lock while it waits for credit, so items keep
  their order and numbers and `close()`, which takes the same lock, half-closes after the items sent before it.
- Taking an item from the stream queues the grant of one item and its bytes, as Rust writes it: after the call ended
  the writer is gone and the grant is dropped.
- `completion()` and `result()` of a stream-request may be awaited again and answer the same end; in Rust the response
  wait is consumed once.

## Consequences

- A caller that forgets `abort()` or `aclose()` leaves the call on its node until the node's own deadline or stream
  reset ends it; the SDK cannot do it from a finaliser.
- `aclose()` waits for the queued frames to be written, so it can wait on a node that stops reading. It is cancellable
  like every await, and a caller that wants a bound wraps it in `asyncio.timeout`.

## Alternatives considered

- Writing from `__del__`. It cannot await and runs at the interpreter's choice.
- `async def close()` and `abort()` that write at once under a lock. A cancelled send or a taken item could lose its
  frame between the credit and the write, and an abort would wait behind a send that holds the lock.
