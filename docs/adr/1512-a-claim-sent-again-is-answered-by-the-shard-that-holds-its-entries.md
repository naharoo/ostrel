# 1512. A claim sent again is answered by the shard that holds its entries, and is refused while that cannot be known

- Status: Accepted
- Date: 2026-12-28

## Context

A claim visits shards in rotation. Sent again after a shard recovered, it could start entries on a second shard. Two things let it: a shard that is passed over because it does not answer may hold entries under the claim id, and a send that is still on its way to a later shard lands after a resend has claimed afresh on an earlier one.

## Decision

Before claiming afresh the router asks the shards, in the order of the claim id, for a prior answer (`replay_claim`, `replay_expired`). A shard answers a replay without writing. The first shard that holds entries answers, whatever the shards before it hold now.

A router remembers the shard it answered each recent claim id from (the last 8192 ids). A claim sent again whose remembered shard gives no definite answer is refused with the `NotExecuted` of that shard, which the caller repeats with the same id: passing it would start entries on another shard under an id that shard holds. A claim whose id is not remembered passes a shard that does not answer, as a first claim must while a shard is down; this applies to `claim_invocations` and `claim_expired` alike.

A router keeps the ids of the claims it is making. A claim sent again while its first send has not finished on this router is refused as `NotExecuted`: the first send may yet land on a shard the resend has already passed, so the resend must not claim on one before it ends. Once the first send has ended the resend replays what it answered.

Because the sends of one claim id are serialised on a router, a settle of the credits on the keeper shard only ever follows the reserve of its own send, and cannot remove the count of another.

A claim id therefore never holds entries on two shards, for the sends of one router; the replay answers what the first send answered, even though a skipped shard has work now.

## Consequences

One extra read per shard on a first claim; a replay needs only the shards that hold its entries. While a shard is down no router starts a claim whose id might be held by it, so a resend waits for its holder: a delivery is delayed, never doubled.

The memory of holders and of the sends in flight belongs to one router: a resend through another router, or after a router restart or past the last 8192 ids, is not anchored by it, and is listed as deferred.
