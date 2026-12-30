# 1572. A deletion of too many ops is a typed refusal that the node answers 400, and every other `Invalid` of a deletion is a fault of the node

- Status: Accepted. Amends [1516](1516-a-contract-deletion-closes-its-ops-to-admission-on-every-shard-before-it-looks-for-their-calls.md)
- Date: 2026-12-30

## Context

A contract deletion on a Backend of several shards is bounded to a number of ops (`DELETION_OPS_BUDGET`), because the lease of its closures grows with it ([1516](1516-a-contract-deletion-closes-its-ops-to-admission-on-every-shard-before-it-looks-for-their-calls.md)). The router refused a larger deletion as `BackendError::Invalid`, and the control port answered every `Invalid` of a deletion as a bad request, naming its detail. `Invalid` is also what an adapter answered for a reply of a shard that did not parse, which is a fault of the node and not of the caller: a caller was told 400 for a Backend that misbehaved.

## Decision

- A deletion of more ops than the budget is answered `ContractDeletion::TooManyOps { ops, budget }` by the router, nothing is done, and the registry carries it as `DeleteError::TooManyOps`. The control port answers it as an invalid request that names the count and the limit (HTTP 400). It is the only deletion refusal the caller can fix by sending a smaller deletion.
- Every other `BackendError::Invalid` of a deletion is a fault of the node: the control port answers it as an internal write failure and does not tell the caller its detail.
- A reply of a Redis shard's closure step that does not parse (an unknown tag or call id) is `BackendError::UnexpectedReply`, as the adapter answers a reply it cannot read everywhere else, and so reaches the caller as internal.

## Consequences

A caller can tell "send fewer ops" from "the gateway is broken" by the status alone. A new Backend must not use `Invalid` for what the caller cannot fix, as its detail is no longer shown. `ContractDeletion` gains a variant, so a consumer matches it explicitly.
