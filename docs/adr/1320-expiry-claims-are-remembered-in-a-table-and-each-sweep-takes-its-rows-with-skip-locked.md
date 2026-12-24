# 1320. Expiry claims are remembered in a table and each sweep takes its rows with SKIP LOCKED

- Status: Accepted
- Date: 2026-12-24

## Context

The expiry machinery of the Postgres Backend claims the entries of the expiry table that are due, holds them hidden
for the claim's ttl, and removes or releases them on request; the sweeps delete what has lapsed in batches. The
semantics are those of the Redis Backend: a claim id sent again answers what the claim holds, another batch or ttl
under the same id is refused, and an acknowledgement or release acts only on an entry whose holder is that claim.

## Decision

- `claim_expired(claim_id, kind, batch, ttl)` selects the due entries of the kind earliest first `FOR UPDATE SKIP
  LOCKED` and moves each one's `due_at` to the end of the hold, setting `claim_id` and `held_until` to that time. A
  claim is remembered in `expiry_claims (kind, claim_id, batch, claim_ttl, hidden_until)` while its hold lasts: a
  repeat returns the entries the claim still holds, a repeat with another batch or ttl is `Invalid`, and a record
  whose hold lapsed is deleted by the next claim of the kind, so its id claims afresh. The advisory lock of the
  claim id is taken first, so two sends at once are one claim.
- `ack_expired` and `release_expired` act on an entry only while `claim_id` is the claim's and `held_until` is the
  hold the claim recorded. Every transition that writes an entry clears its holder, so an entry that moved is not the
  claim's. An entry another transaction holds is passed, never waited for.
- A sweep of calls deletes each expired call through `purge_call`, then the rows of `claims` past the replay window;
  only calls are counted. A sweep of results drops the result and branch payloads of an expired call once (flag
  `result_dropped`). A sweep of Dedup Records deletes the expired records, then the expired answers, then looks at
  in-flight records oldest first by `looked_at`: a record whose call lives goes to the back by the next number of the
  sequence `dedup_looks`, one whose call is gone is deleted. A sweep of quotas deletes the spent rate states, then the
  slots of calls that hold none. Every sweep stays within its batch and refuses a batch of none.
- Every sweep takes its rows `SKIP LOCKED`, so concurrent sweeps share the work.

## Consequences

Claim rows no longer outlive the replay window, and the two rows of deferred work about them are closed. The sweeps
need indexes on the expiry columns they read, which the call and claim parts create. A sweep passes a call row a
transition holds and meets it on its next pass.
