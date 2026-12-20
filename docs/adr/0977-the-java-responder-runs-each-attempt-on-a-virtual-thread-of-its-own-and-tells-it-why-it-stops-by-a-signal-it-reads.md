# 0977. The Java responder runs each attempt on a virtual thread of its own and tells it why it stops by a signal it reads

- Status: Accepted. The paragraph *No tracer* is amended by [1047](1047-the-java-sdk-sends-the-trace-context-through-the-opentelemetry-api-alone-and-ends-the-span-of-a-call-where-the-rust-sdk-does.md)
- Date: 2026-12-20

## Context

A Rust handler is a future the runtime polls: the runtime can drop it, `select!` between it and a timer, and wake it from a `watch` channel. A Java handler is a method that blocks a thread, so none of that is available. [0973](0973-the-java-responder-is-one-actor-thread-per-responder-that-owns-its-state-and-is-told-everything-by-events.md) made the responder one actor thread; this records what a handler runs on and how it is stopped, where that differs from Rust.

## Decision

**A thread per attempt.** `Attempts.start` runs the handler of an invocation on a virtual thread named `ostrel-handler`, which ends by putting its outcome on a queue and waking the actor with an `Event.Wake`. The actor never touches a handler's state and a handler never touches the actor's: the queue, the `StopSignal`, the `ProgressSlot` and the `Port` of a stream are the only things the two threads share, each under its own lock. A handler that finishes after its attempt was forgotten (the node said it is gone, or acknowledged its result, or the Session that carried its stream was lost) posts nothing.

**A stop is a signal the handler reads.** `StopSignal` keeps the first reason an attempt was stopped for; `Ctx.cancellation()`, `isCancelled()` and `awaitCancelled()` read it, and a wait on a `Port` is released by it. The reasons are the Rust ones: requested (with the node's reason), the deadline, gone, the drain timeout, the end of the stream the node made, the Session lost. An attempt the runtime forgets is told it is gone, as Rust's closed `watch` channel is read.

**Nothing is stopped by force except for a drain timeout.** A handler is never interrupted for its deadline or a cancel: it is told and decides how to wind down. When the drain timeout of its registration passes, Rust drops the future; Java interrupts the thread, because no other way ends a handler that does not read the signal. The attempt is reported failed (`DRAIN_TIMEOUT`) when the timeout passes, whatever the thread does after the interrupt, and what the thread returns is ignored. A handler that swallows the interrupt keeps running with its result unread; it can only be ended by the process.

**A wait the handler makes has an end the node controls.** `Ctx.awaitCancelled()`, a send that waits for credit and a read that waits for an item have no timer of their own: each ends when the attempt is stopped, and the attempt is stopped at the latest when the Session that carries it breaks, which the node's silence for a lease ttl does ([0974](0974-a-session-the-java-responder-opened-is-bounded-until-the-welcome-and-until-every-registered-and-says-which-did-not-arrive.md)). `Ctx.awaitCancelled(Duration)` is the bounded form. A thread interrupted in any of these keeps its interrupt flag and ends the wait with a `CancellationException` (a send ends with `SendException` of kind `INTERRUPTED`), which is a panic if the handler lets it through.

**The deadline is a timer the runtime sets, not a `select!`.** The timer is the wait `sdk-handler-deadline`, set from the time left the node named when the invocation arrived (none is set when it named none, and a zero time left stops the handler before it starts). It stops the attempt for its deadline; the cancelled error the handler then returns is held, not sent, unless the node asked for the stop, exactly as in Rust.

**No tracer.** Rust opens a span for the handler in the caller's trace. This SDK has no tracer and takes no dependency on one: `Ctx.trace()` gives the trace id of a valid version 00 `traceparent` and the decoded baggage for the handler to continue in whatever tracer it uses, and the Java caller side does not write a `traceparent` for the same reason (the two trace scenarios of the caller side stay failing).

## Consequences

A handler written for the Rust runtime that never reads its stop signal behaves the same here until its deadline or drain timeout, and is the only kind that can outlive its attempt. A handler that blocks in code that does not respond to an interrupt cannot be ended by a drain timeout; the responder still leaves when its timeout passes.

What would change this: a Java release in which a virtual thread can be stopped without its cooperation, or an OpenTelemetry API the SDK may depend on, which would give the handler its span.
