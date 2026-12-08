# 0147. A handler returns a `HandlerError`, which marks a declared error retryable, carries its message, or reports its cancellation

- Status: Accepted
- Date: 2026-12-07

## Context

The generated handler returned the op's error union, so a declared error was always sent not retryable with no message, and a handler could not report that it stopped because its call was cancelled.

## Decision

A handler returns `Result<Response, HandlerError<OpError>>`. An error value of the union becomes one with `?` or `.into()`; `.retryable()` and `.with_message(..)`, generated on each union, set the flags `AppError.retryable` and `AppError.message` carry. Neither is set by default. `Ctx::cancelled_error()` returns `HandlerError::cancelled()` for any op, whatever it declares, and it is sent as `Result{cancelled}`; `.retryable()` and `.with_message(..)` leave a cancellation unchanged. `Ctx::cancelled_error` used to return why the attempt stopped; that is now `Ctx::cancellation()`. What a returned cancellation is sent as depends on whether the node asked the attempt to stop: if it did (a `CancelInvocation`, or a heartbeat answer saying a cancel was requested, whichever came first and whether before or after the handler returned), it is sent as the cancel ack; if the runtime stopped the handler for its own deadline and the node has asked nothing, the attempt stays in flight: it keeps its place among the attempts the responder holds, so the credits it grants stay right, its lease keeps being renewed by the heartbeats, and the cancellation is held until the node asks the attempt to stop, when the cancel ack is sent as above, or says the attempt is gone, when it is dropped. Nothing is forgotten silently: an attempt that sent nothing would otherwise leave the node's call `RUNNING` until its lease ran out, holding its dedup record, quota slot and group slot, and take a slot of the registration's capacity for good. The node's own deadline ends the call (`DEADLINE_EXCEEDED`, with `ATTEMPT_TIMEOUT` where the op has an attempt timeout), which a policy that retries `RESPONDER_FAILED` alone does not retry, and then tells the held attempt to stop or that it is gone. When the drain timeout passes while a cancellation is held, the attempt is reported as any attempt still running then. A cancellation returned when nothing stopped the attempt is sent as it is, and the node ends that call `RESPONDER_FAILED/UNREQUESTED_CANCEL`. The end-to-end scenarios pin each. `Ctx` also exposes `attempt_deadline()` (none where the op has no attempt timeout; `deadline()` stays the earlier of the two) and `declared_errors()`.

## Consequences

- Every handler of the workspace changed its return type.
- The tenant was already on `Ctx`; the progress interval and the request and response types are not exposed, as the spec's list does not name them.
