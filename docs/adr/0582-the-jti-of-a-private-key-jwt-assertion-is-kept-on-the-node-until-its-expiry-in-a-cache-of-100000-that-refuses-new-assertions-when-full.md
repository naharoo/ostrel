# 0582. The jti of a private_key_jwt assertion is kept on the node until its expiry in a cache of 100,000 that refuses new assertions when full

- Status: Accepted. Amended by [0670](0670-the-jti-of-an-assertion-is-used-up-after-the-clients-bucket-is-spent-so-a-throttled-assertion-may-be-sent-again.md)
- Date: 2026-12-16

## Context

Replay of an assertion is caught by remembering its `jti` until its `exp` ([§25.2.2](../spec/25-auth.md): node-local, a replay at another node within the window is an accepted limitation). A cache that is not bounded is a memory the senders of valid assertions can grow, and one that evicts to stay bounded lets a flood of new assertions push out a `jti` that can then be replayed.

## Decision

- The cache holds at most 100,000 live entries per node (`JTI_CACHE_CAPACITY`), each keyed by the Client and the `jti` (the same `jti` of two Clients is two assertions) and kept until the `exp` of its assertion, on the injected clock; an entry whose expiry has come is forgotten and frees its slot.
- A new assertion is refused when the cache is full of live entries: nothing live is ever evicted. The refusal is `temporarily_unavailable` (the node is the cause, the Client may try again with a new assertion), not `invalid_client`, and it gives no authentication failure reason, since it is a limit and not a refused credential.
- The `jti` is remembered only after the rest of the assertion verified, in one step that checks and inserts, so a refused assertion does not use its `jti` up and two presentations at once admit one.
- The cache is in the node's memory and nothing reaches a Backend: `ostrel-auth` cannot depend on the Backend.

## Consequences

At 100,000 assertions in at most five minutes a node refuses new ones until some expire, about 333 a second per node; the token endpoint's own rate limits are well below that. A restart forgets the `jti`s, which the five minute bound limits to the assertions already presented before it.
