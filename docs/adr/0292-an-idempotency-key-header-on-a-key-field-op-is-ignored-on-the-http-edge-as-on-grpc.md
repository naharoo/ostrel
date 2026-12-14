# 0292. An `Idempotency-Key` header on an op whose key is a request field is ignored on the HTTP edge, as it is on gRPC

- Status: Accepted
- Date: 2026-12-13

## Context

[§14.2](../spec/14-idempotency-dedup.md) says of a `key_field` op: "A caller-supplied out-of-band key is ignored (warning logged at DEBUG)." `ostrel-core/src/admission/idempotency_key.rs` does exactly that for a key the gRPC `CallHeader` carries. [§31](../spec/31-milestones.md) listed the HTTP `Idempotency-Key` header on such an op among the questions M5 must decide. It is not open: the sentence is normative and not `[SD]`.

## Decision

The HTTP edge hands the `Idempotency-Key` header to admission as the out-of-band key, as the gRPC edge hands the key of its header. For an op whose key is a request field, admission ignores it and logs at DEBUG. The HTTP edge adds no rule, no refusal and no response header for it.

An op therefore behaves the same whichever edge calls it, and a duplicate sent over the other edge reaches the same dedup record.

## Consequences

Nothing is built for this decision; the edge must add nothing. A test over HTTP pins that the header on a `key_field` op changes neither the dedup scope nor the outcome. `Preference-Applied` is not used to signal the ignored key: it names a honoured `Prefer` token only.

## Alternatives considered

Refusing the header with `REJECTED/INVALID_ARGUMENT`. It makes one request behave differently on the two edges, which is a product change to §14.2, not an edge decision.
