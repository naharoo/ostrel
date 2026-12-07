# 0147. A handler returns a `HandlerError`, which marks a declared error retryable, carries its message, or reports its cancellation

- Status: Accepted
- Date: 2026-12-07

## Context

The generated handler returned the op's error union, so a declared error was always sent not retryable with no message, and a handler could not report that it stopped because its call was cancelled.

## Decision

A handler returns `Result<Response, HandlerError<OpError>>`. An error value of the union becomes one with `?` or `.into()`; `.retryable()` and `.with_message(..)`, generated on each union, set the flags `AppError.retryable` and `AppError.message` carry. Neither is set by default. `Ctx::cancelled_error()` returns `HandlerError::cancelled()` for any op, whatever it declares, and it is sent as `Result{cancelled}`; `.retryable()` and `.with_message(..)` leave a cancellation unchanged. `Ctx::cancelled_error` used to return why the attempt stopped; that is now `Ctx::cancellation()`. A cancellation returned when nothing cancelled the attempt is sent as it is: the node ends that call `RESPONDER_FAILED/UNREQUESTED_CANCEL`, which the end-to-end scenarios pin. `Ctx` also exposes `attempt_deadline()` (none where the op has no attempt timeout; `deadline()` stays the earlier of the two) and `declared_errors()`.

## Consequences

- Every handler of the workspace changed its return type.
- The tenant was already on `Ctx`; the progress interval and the request and response types are not exposed, as the spec's list does not name them.
