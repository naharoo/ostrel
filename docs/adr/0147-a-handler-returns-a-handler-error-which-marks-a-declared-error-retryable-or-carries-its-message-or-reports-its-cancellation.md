# 0147. A handler returns a `HandlerError`, which marks a declared error retryable, carries its message, or reports its cancellation

- Status: Accepted
- Date: 2026-12-07

## Context

The generated handler returned the op's error union, so a declared error was always sent not retryable with no message, and a handler could not report that it stopped because its call was cancelled.

## Decision

A handler returns `Result<Response, HandlerError<OpError>>`. An error value of the union becomes one with `?` or `.into()`; `.retryable()` and `.with_message(..)`, generated on each union, set the flags `AppError.retryable` and `AppError.message` carry. Neither is set by default. `Ctx::cancelled_error()` returns `HandlerError::cancelled()` for any op, whatever it declares, and it is sent as `Result{cancelled}`; `.retryable()` and `.with_message(..)` leave a cancellation unchanged. `Ctx::cancelled_error` used to return why the attempt stopped; that is now `Ctx::cancellation()`. What a returned cancellation is sent as depends on why the runtime told the handler to stop, the first reason being the one that counts: stopped by a cancel the node sent (a `CancelInvocation`, or a heartbeat answer saying a cancel was requested), it is sent as the cancel ack; stopped by the runtime's own deadline timer, it is not sent at all, the attempt is forgotten and the node's own deadline ends the call (`DEADLINE_EXCEEDED`, with `ATTEMPT_TIMEOUT` where the op has an attempt timeout), which a policy that retries `RESPONDER_FAILED` alone does not retry; not stopped at all, it is sent as it is, and the node ends that call `RESPONDER_FAILED/UNREQUESTED_CANCEL`. The end-to-end scenarios pin each. `Ctx` also exposes `attempt_deadline()` (none where the op has no attempt timeout; `deadline()` stays the earlier of the two) and `declared_errors()`.

## Consequences

- Every handler of the workspace changed its return type.
- The tenant was already on `Ctx`; the progress interval and the request and response types are not exposed, as the spec's list does not name them.
