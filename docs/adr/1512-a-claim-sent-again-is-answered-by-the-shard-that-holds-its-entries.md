# 1512. A claim sent again is answered by the shard that holds its entries, and is refused while that cannot be known

- Status: Accepted
- Date: 2026-12-28

## Context

A claim visits shards in rotation. Sent again after a shard recovered, it could start entries on a second shard. Two things let it: a shard that is passed over because it does not answer may hold entries under the claim id, and a send that is still on its way to a later shard lands after a resend has claimed afresh on an earlier one.

## Decision

Before claiming afresh the router asks the shards, in the order of the claim id, for a prior answer (`replay_claim`, `replay_expired`). A shard answers a replay without writing. The first shard that holds entries answers, whatever the shards before it hold now.

A claim id is anchored on the shard it first visits (`start_shard`, the first of its visit order). Before any shard is asked to claim, the router calls `open_claim_anchor` on that shard with an owner token of its own (`AnchorOwner`) and a lease (`CLAIM_ANCHOR_LEASE`, thirty seconds): in one atomic step it answers the mark of the id (`Absent` where there is none) and takes the mark for that owner as `Open`. Another owner's mark that is still within its lease is not taken: the step answers `Occupied` and the router refuses the send as `NotExecuted`, which the caller repeats with the same id. A mark whose lease has passed is taken over. When the send ends the router calls `settle_claim_anchor` as the same owner: the shard that holds the entries (`Held`), or the removal of the mark (`Absent`) when nothing was claimed or the send was refused before anything started, or `Open` again when the send failed without proving that nothing executed, so that no other router is kept away for the whole lease. A settle by an owner that does not hold the mark, including one whose lease passed and whose mark was taken over, changes nothing. The anchor of an expiry claim and of an invocations claim of one id are apart.

The anchor names who may hold entries under the id: `Absent` nobody, `Held(shard)` that shard, `Open` any shard (a send began and was not seen to end). A claim sent again asks those shards, in visit order, through the last that may hold entries. One that cannot be asked refuses the claim with its `NotExecuted`, which the caller repeats with the same id: passing it would start entries on another shard under an id that shard holds. A shard that is not named by the anchor is passed when it does not answer, as a first claim must while a shard is down. A claim whose anchor shard gives no answer is refused and takes nothing. This holds for a resend through another router, after a restart and past the router's memory, and applies to `claim_invocations` and `claim_expired` alike. A mark that cannot be settled stays `Open`, which only makes a resend ask every shard.

The mark lasts twice the claim replay window (`CLAIM_ANCHOR_RETENTION`), because it is made before the claim and so must end after the entries it names do; the Backend of one shard keeps no mark and does not ask.

A router still remembers the shard it answered each recent claim id from (the last 8192 ids) and names it beside the anchor: a fast path that adds a suspect, never removes one.

The anchor is therefore the serialisation point across routers: two routers sending one claim id at once cannot both start it, whichever shards they visit. Across routers a send is refused rather than made to wait, because a wait would need the router to poll the anchor with a time source it does not have; the refusal is safe because a `NotExecuted` claim is repeated by its caller.

Within one router the sends of one claim id are serialised: a claim sent again while its first send has not finished on this router waits for it, then replays what it answered. The first send may yet land on a shard the resend has already passed, so the resend must not claim before it ends; waiting, not refusing, is what a caller that sends one claim many times at once needs.

Because the sends of one claim id are serialised on a router, a settle of the credits on the keeper shard only ever follows the reserve of its own send, and cannot remove the count of another.

A claim id therefore never holds entries on two shards; the replay answers what the first send answered, even though a skipped shard has work now.

## Consequences

A first claim of a fresh id asks no shard for a replay; a replay needs only the shards the anchor names. While a shard is down no router starts a claim whose id might be held by it, so a resend waits for its holder: a delivery is delayed, never doubled.

One extra step on the anchor shard before a claim and one after it; a claim whose anchor shard is down is refused, though its other shards are up.
