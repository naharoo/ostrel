# 1076. An invocation whose exchange pattern is unspecified or unknown fails that attempt, and a heartbeat ack attempt state the SDK cannot name ends the session

- Status: Accepted
- Date: 2026-12-21

## Context

A conformant node writes the exchange pattern of the op in every `Invocation`, `REQUEST_RESPONSE` for a unary op. An SDK that reads an unspecified or unnamed pattern as unary runs a streaming op's handler without its stream: the handler answers a request it never received, or items are lost, and the result reaches a caller as if the op had run correctly. Everything else about an `Invocation` the SDK cannot read already fails that one attempt and nothing else (an attempt, an op or a registration that does not parse, a missing deadline, a missing client). The state of an attempt in a `HeartbeatAck` says whether a running handler is to be stopped; every port already ends the session on a state it cannot name.

## Decision

- `Invocation.exchange_pattern` zero or a number that names no pattern: the invocation is unreadable like a missing client. That attempt fails with the failure every unreadable invocation of a registration the responder holds is answered with; the session, the other attempts and the registration's credit are untouched, and the handler is not run.
- `HeartbeatAck.attempts[].state` zero or a number that names no state, at any position of the list: a violation of the session, which ends as for any frame the SDK cannot read (the session is lost and the responder resumes); no attempt of the list is acted on.

**What the scenarios assert, and what they cannot.** They assert that the session ends on a bad state at any position of the list, with the first attempt readable and one the SDK would act on (`GONE`, `CANCEL_REQUESTED`). They do not prove that no attempt is acted on: an attempt acted on just before the session ended leaves no effect that any driver reports, since the handler's stop is never reported once its session is gone and a frame queued behind the end is dropped. This was tried and not assumed: the Rust reader was mutated to act on the readable attempts before ending the session on the bad one, with the scenarios extended by a second, healthy responder whose stop report gives the first one's its chance to appear, and every scenario stayed green; the extension was dropped as a check that could not fail. That no attempt is acted on holds by construction, as each port's reader returns the violation instead of a list and so hands nothing to act on, and is covered by the unit tests of the readers, not by a scenario.

## Consequences

The ports that read an unspecified pattern as unary change. A node that sends no pattern for a unary op is broken and is now told so on the one attempt.

## Alternatives considered

- *End the session for an unreadable pattern.* Refused: every other unreadable invocation fails only its attempt, and the others on the session did nothing wrong.
