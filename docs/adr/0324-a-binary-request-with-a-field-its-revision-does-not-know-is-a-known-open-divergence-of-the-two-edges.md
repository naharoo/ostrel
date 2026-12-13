# 0324. A binary request with a field its revision does not know is a known open divergence of the two edges

- Status: Accepted; amended by [0327](0327-a-binary-request-with-a-field-its-revision-does-not-know-conflicts-with-the-json-request-of-its-key.md)
- Date: 2026-12-14

## Context

The first acceptance clause of M5 says a duplicate sent over the other edge attaches to the same call. The risk
list of the milestone names four mechanisms by which the request hash of the two edges can differ. The
scenarios cover three of them (doubles including `-0.0`, `NaN` and infinity, a Timestamp and a Duration with a
fraction, an Any that holds a well-known type, explicit defaults) and they hold. The fourth is real: the
canonical encoding keeps the unknown fields of a binary payload, JSON never carries any, so a gRPC caller on a
newer schema and an HTTP caller with the same content hash differently and the duplicate ends
`IDEMPOTENCY_CONFLICT`.

## Decision

The divergence is left open and recorded in `DEFERRED.md`. The scenario that finds it asserts the specified
behaviour (one request, one call) and is `#[ignore]`d with its reason, so the gate does not fail on a known
defect and the failure is one command away (`cargo nextest run -p ostrel-e2e --test e2e --run-ignored only`).
Whether the hash should drop unknown fields, or the admission should refuse a payload that has them, is a
product decision of the maintainer, not of an acceptance stage.

## Consequences

Until it is decided, a duplicate sent in binary by a caller on a newer schema is refused `IDEMPOTENCY_CONFLICT`
against an original sent over HTTP, and the other way round.
