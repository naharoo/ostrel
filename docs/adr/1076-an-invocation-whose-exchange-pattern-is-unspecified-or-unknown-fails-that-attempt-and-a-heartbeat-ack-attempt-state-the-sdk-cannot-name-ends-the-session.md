# 1076. An invocation whose exchange pattern is unspecified or unknown fails that attempt, and a heartbeat ack attempt state the SDK cannot name ends the session

- Status: Accepted
- Date: 2026-12-21

## Context

A conformant node writes the exchange pattern of the op in every `Invocation`, `REQUEST_RESPONSE` for a unary op. An SDK that reads an unspecified or unnamed pattern as unary runs a streaming op's handler without its stream: the handler answers a request it never received, or items are lost, and the result reaches a caller as if the op had run correctly. Everything else about an `Invocation` the SDK cannot read already fails that one attempt and nothing else (an attempt, an op or a registration that does not parse, a missing deadline, a missing client). The state of an attempt in a `HeartbeatAck` says whether a running handler is to be stopped; every port already ends the session on a state it cannot name.

## Decision

- `Invocation.exchange_pattern` zero or a number that names no pattern: the invocation is unreadable like a missing client. That attempt fails with the failure every unreadable invocation of a registration the responder holds is answered with; the session, the other attempts and the registration's credit are untouched, and the handler is not run.
- `HeartbeatAck.attempts[].state` zero or a number that names no state, at any position of the list: a violation of the session, which ends as for any frame the SDK cannot read (the session is lost and the responder resumes); no attempt of the list is acted on.

## Consequences

The ports that read an unspecified pattern as unary change. A node that sends no pattern for a unary op is broken and is now told so on the one attempt.

## Alternatives considered

- *End the session for an unreadable pattern.* Refused: every other unreadable invocation fails only its attempt, and the others on the session did nothing wrong.
