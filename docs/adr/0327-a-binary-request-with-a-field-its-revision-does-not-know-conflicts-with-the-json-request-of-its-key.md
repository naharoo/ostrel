# 0327. A binary request with a field its revision does not know conflicts with the JSON request of its key

- Status: Accepted. Supersedes [0324](0324-a-binary-request-with-a-field-its-revision-does-not-know-is-a-known-open-divergence-of-the-two-edges.md)
- Date: 2026-12-14

## Context

[ADR 0324](0324-a-binary-request-with-a-field-its-revision-does-not-know-is-a-known-open-divergence-of-the-two-edges.md)
left open whether a binary request that carries a field its revision does not know, sent under the key of a JSON
request of "the same content", should attach to it. The canonical encoding keeps the unknown fields of a binary
payload, and JSON never carries any, so the second request is refused `IDEMPOTENCY_CONFLICT`.

## Decision

The divergence is settled, and the behaviour stays as it is. The binary payload carries more content than the
JSON one, so the two are not the same request, and a reused key with different content is
`IDEMPOTENCY_CONFLICT` on every edge. The hash does not drop unknown fields: that would let two materially
different payloads share one key, attach the second to the first and deliver the first payload's content to the
Responder, which is silent loss of the content a caller sent, where a conflict is loud.

The first acceptance clause asks that the same request deduplicates alike across the edges. A binary payload with
a field JSON cannot express is not the same request. Floats, `-0.0`, `NaN`, a `Timestamp`, a `Duration`, an `Any`
and explicit defaults hash equal across the forms, as that clause wanted. The scenario asserts the conflict and
is not ignored.

## Consequences

- A caller on a newer schema that retries over HTTP a request it first sent in binary with a field the node's
  revision lacks is told `IDEMPOTENCY_CONFLICT` and must retry in the form it began with.
- Nothing is left to decide: the `DEFERRED.md` row of ADR 0324 is deleted.
