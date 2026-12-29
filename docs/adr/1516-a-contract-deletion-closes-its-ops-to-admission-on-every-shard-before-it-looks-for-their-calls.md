# 1516. A contract deletion closes its ops to admission on every shard before it looks for their calls

- Status: Accepted. Amends [1514](1514-a-contract-deletion-is-decided-by-the-home-shard-before-the-use-of-its-ops-is-looked-at.md)
- Date: 2026-12-29

## Context

A contract is stored on the home shard while its ops are called on every shard. The router looked for calls of the ops on every shard and then deleted on the home shard: a call admitted between the two could outlive its contract.

## Decision

A deletion that would be written takes four steps, and no step compares times read from two shards:

1. It closes the ops of the contract on every shard, for a lease and under an owner of its own (`close_ops`). A shard refuses `admit` and `admit_placed` of a call of a closed op as a conflict. Another deletion's closure within its lease makes the answer `Occupied`, and the deletion is refused as not executed and retryable.
2. It looks for calls that are not terminal on every shard. A call admitted before a shard's closure is seen by the look; none is admitted after it. If one is found, the deletion is refused as in use.
3. It asks every shard whether its closure still holds for the owner (`ops_closed_for`). A closure whose lease passed, or that another owner took over, refuses the deletion as not executed.
4. It writes the deletion on the home shard, which still checks the calls of its own slots atomically, and then reopens the ops it closed (`reopen_ops`), whatever the answer was.

A shard that cannot be asked at any step refuses the deletion as not executed and retryable, and the ops are reopened on the shards that can be. A router that dies in the middle leaves the ops closed for no longer than the lease.

A Backend of one shard deletes as before.

## Consequences

No call outlives the contract it was admitted under, on memory and on Redis. The window of a closure costs the admission of calls of the ops of a contract that is being deleted, which is what the deletion is for. Postgres has no shardable implementation, so it is untouched.
