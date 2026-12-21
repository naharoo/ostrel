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

**Not asserted.** The scenarios of `Welcome.sdk_status` assert that the session registers and serves, and nothing else: the only effect of `DEPRECATED` is a warning in the SDK's own log, which the conformance vocabulary has no way to observe in any port, and the scenario of a deprecated Welcome passes just the same. A port that read an unknown status as `DEPRECATED` (the reading refused below) would therefore pass them. The half of the decision that no deprecation is reported rests on the reading of the code and on the unit tests of the SDKs; it is a reading named as unasserted, not one the suite proves. Observing the warning needs a log capture in each of four drivers and is a row of `docs/DEFERRED.md`.

An SDK never ends a session or keeps a handler running because of one of these three numbers. `STREAM_INTERRUPTED` is the code the SDK reports for a stream it lost, so the application sees a stream that ended for a reason it cannot tell, the honest reading.

## Alternatives considered

- *Treat an unknown `sdk_status` as a violation.* Refused: it would end a session over a warning level.
- *Treat an unknown `sdk_status` as `DEPRECATED` to warn.* Refused: a warning for a state nobody said.
