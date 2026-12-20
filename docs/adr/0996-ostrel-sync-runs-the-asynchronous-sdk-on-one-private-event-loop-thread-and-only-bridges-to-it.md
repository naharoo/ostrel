# 0996. `ostrel.sync` runs the asynchronous SDK on one private event loop thread and only bridges to it

- Status: Accepted
- Date: 2026-12-20

## Context

Many Python programs have no event loop: scripts, tools, Django views, notebooks. The Rust sdk has no blocking counterpart: `blocking` and `block_on` appear in `crates/ostrel-sdk/src` only in three test files (`manual_time_test.rs`, `transport_test.rs`, `transport_tls_test.rs`), so there is nothing to mirror, and the Python surface is defined here. The rule is that nothing of the protocol is implemented twice: a blocking face that re-implemented submission, resubmission, attach or streaming would drift from the asynchronous sdk.

## Decision

`ostrel.sync` (`src/ostrel/sync.py`) holds one private asyncio event loop, running in a daemon thread named `ostrel-sync` that a `sync.Ostrel` starts when it connects and joins when it closes. Every blocking method hands a coroutine of the asynchronous `ostrel.Ostrel` to that loop and waits for the result in the calling thread. The asynchronous client, its handles, streams and responder are the very objects that run; the wrapper adds no protocol logic.

- **Results and errors are the asynchronous sdk's, unchanged.** A call returns the response message or raises `CallFailed` or the op's declared error; `connect` raises `ConfigError`, `TokenError` or `AuthorityError`. The wrapper raises only two exceptions of its own: `InsideEventLoopError` and `ClosedError`.
- **Bridged objects.** The handle of `start`, the branches of `branches` and `attach_branches`, the attachment of `attach`, the three streams (`request_stream`, `stream_request`, `channel`) and `Ready` come back as a bridge: every coroutine method blocks, every other method is called on the private loop, iteration is `for` and `next`, and `with` closes a stream. A bridge refuses names that start with an underscore and iteration or `with` on an object that has none. A `Collected` is a plain value and is returned as it is.
- **A responder.** `client.serve(handlers)` returns `sync.Serve`: the builder methods are those of `ostrel.Serve`, `run()` blocks until the responder ends, and `stop()` may be called from any thread to drain it as `run_until` does. Handlers stay coroutine functions and run on the private loop, as do callbacks given to a blocking method; a handler that blocks the thread stops every call of that client.
- **Generated stubs.** `client.client(OrdersClient)` builds the stub class of a generated module over the asynchronous client and returns it bridged: its coroutine methods block, and the streams and handles it returns are bridged. The generated code needs no change and no sync variant to work. What it lacks is typing: a type checker sees the coroutine methods of the async stub, not their blocking results. A generated blocking stub would give that; it is a decision for the code generator, not made here.
- **Inside a running loop.** Every blocking method, `connect` and `close` call `asyncio.get_running_loop()` first and raise `InsideEventLoopError` before anything is created or waited for, so a call from a coroutine fails at once instead of deadlocking the loop that would have to serve it. The refused coroutine is closed, so no "never awaited" warning follows.
- **Closing.** `close()` (and leaving a `with` block) cancels everything running on the loop, so a thread still waiting in a blocking method raises `ClosedError`; then it runs `aclose` of the asynchronous client, stops the loop and joins the thread. Closing twice, or from two threads, waits for the first and does nothing more. After close every method raises `ClosedError`, and `Serve.stop` and `Serve.run` do too. A `connect` that fails closes the loop it made before it raises, leaving no thread.
- **Interrupts and cancellation.** A `KeyboardInterrupt` (a SIGINT delivered to the main thread while it waits) cancels the call it waits for, or for `Serve.run` stops the responder as `stop()` does and so drains it, waits until that has ended, and then raises the `KeyboardInterrupt`. A coroutine that is cancelled otherwise surfaces as `ClosedError`, because only a close cancels one. A caller cancels a call by `handle.cancel()` or `client.cancel(call_id)`, as in the asynchronous sdk. Only the main thread receives SIGINT; a blocked call in another thread is ended by `close()`.
- **Thread safety.** A `sync.Ostrel` may be used from any number of threads: submissions are admitted under one lock and run on the one loop. One bridge (a stream, a handle, a branch iterator) is for one thread at a time, as the asynchronous object is for one task. Closing may happen from any thread.

## Consequences

A blocking program uses `with ostrel.sync.Ostrel.connect(config) as client:` and the ops and stubs of the asynchronous surface. The cost is a thread and a hop through the loop for each call, and the rule that a handler never blocks. A change to the asynchronous sdk is a change to the blocking face with no further work, except for a new type of object a method returns, which `_BRIDGED` must name.

Found while testing it: closing an asynchronous stream while the call ends could raise `CancelledError` from the writer task the call's end cancels (`_Running.close` awaited that task); it now waits for it with `asyncio.wait`. This is a defect of the asynchronous sdk, fixed with its own test (`tests/test_streaming_writer.py::test_a_close_that_waits_for_a_write_is_not_cancelled_by_the_call_ending_meanwhile`).

## Not verified

The tests run on Linux with CPython 3.11. Windows (where SIGINT does not interrupt a thread's lock wait the same way), other interpreters, a blocking stub against the golden stub and a node, and use after `os.fork` were not exercised.
