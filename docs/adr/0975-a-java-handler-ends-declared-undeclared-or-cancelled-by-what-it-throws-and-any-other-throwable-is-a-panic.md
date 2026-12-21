# 0975. A Java handler ends declared, undeclared or cancelled by what it throws, and any other throwable is a panic

- Status: Accepted
- Date: 2026-12-20

## Context

A Rust handler returns `Result<Response, HandlerError<E>>`: a value of the op's error union is a declared error, any other error is undeclared, `cancelled()` is a cancellation, and a panic is caught by the runtime. Java has one checked exception type for what a handler throws on purpose ([0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md)) and every other throwable is, as in Rust, something the handler did not mean ([vocabulary](../../sdks/conformance/vocabulary.md): `fail` is the SDK's own undeclared error, `panic` an exception the handler does not catch).

## Decision

`HandlerException` is final and immutable. Its three kinds are made by:

| Kind | Made by | The call ends |
|---|---|---|
| declared | `HandlerException.declared(error)`, where `error` is a `DeclaredReply` record of the op; `.retryable()` and `.withMessage(text)` return a copy | `APP_ERROR`, with the type name and payload of the record |
| undeclared | `HandlerException.undeclared(String description)` or `undeclared(Throwable cause)` | `RESPONDER_FAILED`, detail `the handler failed with an error the op does not declare`, detail code `UNDECLARED_ERROR` |
| cancelled | `HandlerException.cancelled()` | a cancel acknowledgement, as Rust reports `Handled::Cancelled` |

Anything else a handler throws, a `RuntimeException` or an `Error`, is a panic: the call ends `RESPONDER_FAILED` with the detail `the handler panicked` and no detail code, and the throwable goes to the log of the responder (`System.Logger`, `ERROR`, with the call id) and never to the node. A handler that throws a thread interrupt after the runtime interrupted it for a drain timeout is not reported twice: its attempt was already reported failed.

The text the node receives for `fail` and `panic` is the runtime's, never the handler's: the description of an undeclared error and the message of a panic are logged only.

**The declared type is checked against the op.** A `declared(error)` whose type the op's error decoder does not know, or whose payload that decoder cannot read as that type, is not sent as an `APP_ERROR` (the node would not know what to do with it): it ends the call as undeclared, with a log that names the type. This is the check the Rust generated union makes with the compiler. A request that does not decode as the op's request message is undeclared too, as in Rust, with the description of the parse failure logged.

## Consequences

A handler cannot send an error to a caller that the op's contract does not name, whatever stub it was written against. A stub that declares no errors for an op (`CancelError`, `MoveError`) can still be answered `undeclared` or `cancelled`.

What would change this: a declared-error type that decodes through a decoder the stub cannot supply.
