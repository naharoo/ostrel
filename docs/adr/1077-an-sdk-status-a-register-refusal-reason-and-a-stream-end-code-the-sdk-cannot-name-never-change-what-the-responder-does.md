# 1077. An sdk status, a register refusal reason and a stream end code the SDK cannot name never change what the responder does

- Status: Accepted
- Date: 2026-12-21

## Context

Three fields the responder side reads inform and decide nothing the guarantees rest on. `Welcome.sdk_status` only makes a responder warn: a node that does not support an SDK closes the session, which is the node's decision and not an SDK's reading of a number. `RegisterFailed.reason` says why the node refused; the refusal ends the responder whatever the reason. `StreamEnd.outcome.code` says how the node ended a stream; the responder stops the handler whatever the code.

## Decision

- `Welcome.sdk_status` zero or a number that names no status is read as `SUPPORTED`: the session goes on, registers and serves, and no deprecation is reported.
- `RegisterFailed.reason` zero or a number that names no reason is reported as the SDK's `UNSPECIFIED`, and the responder ends with the refusal as for a named reason.
- `StreamEnd.outcome.code` zero or a number that names no code, and a `StreamEnd` with no outcome, is read as `STREAM_INTERRUPTED`; the handler is stopped as for a named code and the code reported to the application is `STREAM_INTERRUPTED`.

## Consequences

An SDK never ends a session or keeps a handler running because of one of these three numbers. `STREAM_INTERRUPTED` is the code the SDK reports for a stream it lost, so the application sees a stream that ended for a reason it cannot tell, the honest reading.

## Alternatives considered

- *Treat an unknown `sdk_status` as a violation.* Refused: it would end a session over a warning level.
- *Treat an unknown `sdk_status` as `DEPRECATED` to warn.* Refused: a warning for a state nobody said.
