# 0197. A reaper claim carries an id, so that the node repeats it after a lost answer and releases it when it gives up

- Status: Accepted
- Date: 2026-12-09

## Context

A reaper's `claim_expired` hides each entry it returns from every other reaper for the claim hold (`CLAIM_TTL`, 30 s). When the claim timed out at the node while the Backend did not answer, the Backend applied it later, and the entries it hid were claimed by nobody: a call whose responder lived through an outage ended `RESPONDER_LOST`, or was redelivered, up to 30 s after the Backend was back. Every Backend method is idempotent by an identifier the caller chose ([§19.3](../spec/19-backend-abstraction.md), principle 3); the invocation claim already carries its `ClaimId`, the reaper claim did not.

## Decision

1. **A claim a reaper may repeat.** `claim_expired(claim_id, kind, batch, claim_ttl)` is idempotent by `claim_id` within `kind`. While the claim's hold lasts, a replay returns the entries the claim still holds, in the order of their ids, and changes nothing: **the hold stays where the first claim put it**. A replay that extended the hold would let a live node whose answers keep getting lost hide a batch from every other node for ever, because that node would never handle it. The node bounds its handling by the first send of the claim instead (4). A replay with another `batch` or `claim_ttl` is `Invalid` and writes nothing.
2. **What a claim still holds.** An entry is the claim's only while the claim is the one that hid it: an entry acknowledged, removed by its own transition, moved, or claimed by another claim after the hold lapsed is not returned and not released. A claim whose hold has lapsed is no claim; its entries are due and the id claims afresh, so no record outlives its hold.
3. **A claim a node gives up.** `release_expired(kind, claim_id)` makes the entries the live claim still holds due at once, for any reaper, and forgets the claim. A claim that is unknown, lapsed or already released changes nothing, so a replay of the release is harmless.
4. **The reaper.** Each pass claims under an id of its node. A claim answered `Ambiguous` is repeated by the next pass of its kind under the same id and its entries are handled without waiting the hold; a claim the Backend provably never received is not repeated, and a repeat the Backend provably never received keeps the unanswered id for the next try. A repeat is tried once: a repeat answered `Ambiguous` again is released by its id and the next pass claims under a new id (a release that is applied with its answer lost frees the entries; one that is not leaves them to the end of the hold, one hold at most). A pass starts handling an entry only within `HANDLING_WINDOW` of the first send of its claim, repeat or not, which keeps the handling inside the hold, since the hold cannot have begun before the first send; a repeat answered after that window is released by its id at once. A reaper that stops releases the claim of its last pass when that pass left entries unhandled (failed or out of handling time), and the claim whose answer it never read. A node that died neither repeats nor releases: the hold ends its claim, as before.

Adapters: memory keeps the claim (batch, ttl, end of hold) and marks each entry with the claim that hides it; Redis keeps a hash and a set per claim and the entry is the claim's while its score in the index and in the held set both equal the claim's end of hold, the weakness `ack_expired` already accepts.

## Consequences

An entry a lost claim hid is handled at the next pass of the node that lost the answer, not after the hold; a node that drains hands its unhandled entries on at once. The port gains `release_expired` and the claim takes an id, which every implementer forwards; no claim without an id remains. No node can hide entries for more than one hold: a repeat never extends it. An entry a lost answer hid, on a Backend slower than the node's timeout, waits at most one hold when the release is not applied.

## Alternatives considered

Shortening the hold: trades against the time an entry waits when its node dies, and leaves the entries hidden anyway. Keeping an id-less `claim_expired` beside the claim by id: once every reaper claims by id it has no caller, and two claim paths are two behaviours to implement and test in every adapter and decorator, so the port has one claim and takes the id.
