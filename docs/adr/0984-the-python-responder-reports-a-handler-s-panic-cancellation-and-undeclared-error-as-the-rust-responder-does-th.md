# 0984. The Python responder reports a handler's panic, cancellation and undeclared error as the Rust responder does, through exceptions and frozen stop reasons

- Status: Accepted
- Date: 2026-12-20

## Context

The Rust responder runs a handler to a `Handled` value and tells a panic, a cancel it honours and an error the contract does not declare apart. Python has no panic and no `Result`, and a handler there is a coroutine that raises.

## Decision

- A handler that raises an exception it does not catch is a panic: the responder reports `Failed.PANICKED` and logs the exception on the logger `ostrel.responder`.
- A handler that raises `HandlerCancelled` reports `CancelReported`; one that raises an error the contract does not declare reports `Undeclared`.
- The reasons a handler is stopped (requested, deadline passed, gone, session lost, stream ended) are frozen dataclasses with a `name` class variable, so a test compares them by value.
- The faults of the responder are enums carried by error classes (`.fault`), and a test asserts the enum, never the message alone.
- A cancel returned after a deadline that only this runtime noticed leaves the attempt in flight until the node asks for it or says it is gone.
- Resending a result starts at a 100 ms floor, doubles, and is capped at the heartbeat interval; progress is sent at most once a second.

## Consequences

A Python handler author writes ordinary `raise` statements and gets the outcomes Rust gives a returned value. What Python cannot express is Rust's exhaustive `Handled` match; the adapters check at run time what a handler returns. The resend floor and the progress gap are choices the specification leaves open and cost nothing to change.
