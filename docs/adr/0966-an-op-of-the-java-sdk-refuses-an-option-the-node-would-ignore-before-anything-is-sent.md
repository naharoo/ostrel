# 0966. An op of the Java SDK refuses an option the node would ignore before anything is sent

- Status: Accepted
- Date: 2026-12-19

## Context

[0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md), [0955](0955-a-typescript-stub-is-one-module-beside-the-first-file-of-its-contract-importing-protobuf-es-by-namespace-and-calling-the-runtime-through-ops.md) and [0956](0956-a-python-stub-is-one-annotated-module-in-the-package-of-the-messages-with-an-exception-class-per-declared-error-and-calls-the-runtime-through-ops.md) decide which options an op takes, in a form that lets an idempotency key through on an at-least-once op whose key is a request field. The node ignores a header key on such an op, so a caller who named one would believe the call was deduplicated on it when it was not.

## Decision

Where `Op` prepares a call, in this order and each time as `REJECTED` with reason `INVALID_ARGUMENT` and executed `NO`, before anything reaches the wire:

1. A target group on an op not marked `targetsGroup` is refused.
2. An idempotency key, even an empty one, on an op that does not take a key in the header (marked `keyedByHeader` or `generatingMissingKey`) is refused; this includes an op keyed by its request field.
3. A key that is named and empty on an op that takes one is refused.
4. An op with `keyField` whose key field is empty in the request is refused.

A call is marked as one a node can recognise a second submission of only for an at-least-once op. This amends 0952, 0955 and 0956 in what they allow. It contradicts neither the specification nor the Rust reference, whose stub also checks the key field and marks a call only for an at-least-once op, but whose `Call` accepts a header key on any op and leaves the node to ignore it.

## Consequences

A caller learns locally that a key they name is not read. A caller who needs to name a key on a request-keyed op sets the key field of the request.
