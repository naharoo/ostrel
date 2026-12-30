# 1516. A contract deletion closes its ops to admission on every shard before it looks for their calls

- Status: Accepted. Amends [1514](1514-a-contract-deletion-is-decided-by-the-home-shard-before-the-use-of-its-ops-is-looked-at.md). Amended by [1572](1572-a-deletion-of-too-many-ops-is-a-typed-refusal-the-node-answers-400-and-every-other-invalid-of-a-deletion-is-a-fault-of-the-node.md), [1573](1573-the-memory-backend-looks-for-a-live-call-of-an-op-in-one-page.md)
- Date: 2026-12-29

## Context

A contract is stored on the home shard while its ops are called on every shard. The router looked for calls of the ops on every shard and then deleted on the home shard: a call admitted between the two could outlive its contract. A closure that stops admissions for a lease has the same hole a step later: the lease of a shard's closure can pass between the last check and the write, and the shard then admits.

## Decision

A deletion that would be written takes these steps, and no step compares times read from two shards:

1. It closes the ops of the contract on every shard, the home shard first, for a lease and under an owner of its own (`close_ops`). Another deletion's closure within its lease makes the answer `Occupied`, and the deletion is refused as not executed and retryable.
2. It looks for calls that are not terminal on every shard. A call admitted before a shard's closure is seen by the look; none is admitted after it. If one is found, the deletion is refused as in use.
3. It asks every shard whether its closure still holds for the owner (`ops_closed_for`). A closure whose lease passed, or that another owner took over, refuses the deletion as not executed.
4. It writes the deletion on the home shard in one step that also checks that the home closure is held by the owner within its lease (`delete_contract_closed`), and then reopens the ops it closed on every shard (`reopen_ops`), whatever the answer was. A reopening that fails or finds no shard is logged at warn level with the shard and the ops.

A shard refuses `admit` and `admit_placed` of a call of a closed op as not executed, naming the deletion; a send of a call the shard holds already, or an answer it holds for one, is answered as before the closure.

### The closure that lapsed

A closure whose lease passed stays on its shard until it is reopened, taken over or cleared, and the shard refuses an admission that meets it as `Lapsed`. The router then asks the home shard, in one step, whether the contract stands and ends the closures of the op there (`reclaim_ops`). If it stands, it clears the lapsed closure on the shard of the call and admits again; if it does not, the call is refused as the call of a deleted contract. Whether the closure of a deletion holds at the home is decided by the home shard alone, in the step that writes (4) or the step that reclaims, so the two are ordered by that shard and the two orders are:

- the reclaim comes first: the home closure is gone, the write finds no closure of its owner and is refused as not executed, and the admission proceeds under a contract that stands;
- the write comes first: the contract is deleted, the reclaim answers that it does not stand, and the admission is refused.

A deletion that is still running when a shard whose clock is ahead lapses its closure is refused as not executed and may be sent again; no call outlives its contract. A router that dies after step 1 leaves closures that lapse, and the first admission that meets one reopens it, so no op stays closed while its contract stands. A closure that is not reopened for a contract that was deleted refuses admissions of its op as those of a deleted contract, which they are, until the contract is put again.

### The outcome of the caller

A call refused for a closure was not written, so it ends `UNAVAILABLE`, executed `NO`, with `detail_code` `CONTRACT_BEING_DELETED` and a detail that names the deletion, after the node's tries, and not `INTERNAL/BACKEND_AMBIGUOUS`.

### The lease

The closures of a deletion last as long as the commands it sends before its write can take: each is bounded by `command_timeout`, up to twice it where the connection must be re-established first, and there are one closing and one check on each shard, up to two pages of one look for the calls of each op on each shard and the write. A page is one command that reads at most 256 members of the shard's index of the calls of the op in flight, in the order of their call ids; a call leaves that index when it ends, so a page costs what it reads and not what the shard retains. A member whose call is gone is dropped as it is found. The lease is `2 x command_timeout x (shards x (2 x ops + 2) + 1)`, for at most 32 ops, and a deletion of more is refused as the typed `TooManyOps`, which the node answers 400, naming the limit and the number of ops. A look that would need a third page for an op on a shard is refused at once as not executed, which is safe, and the ops stay open. `config check` refuses a `backend.redis.command_timeout` of a Redis of several shards for which the lease passes 30 minutes, the longest a router that dies leaves an op closed.

A Backend of one shard deletes as before.

### What the reclaim costs

`reclaim_ops` ends every closure of the ops on the home shard, of any owner, lapsed or not. That is correct, as the contract stands, but a rival deletion running at the time fails its check as not executed and is sent again.

## Consequences

No call outlives the contract it was admitted under, on memory and on Redis, whichever clock of a shard is ahead. The window of a closure costs the admission of calls of the ops of a contract that is being deleted, which is what the deletion is for. A Redis of many shards needs a short command timeout. Postgres has no shardable implementation, so it is untouched.
