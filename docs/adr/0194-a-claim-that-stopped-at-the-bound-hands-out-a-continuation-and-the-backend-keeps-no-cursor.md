# 0194. A claim that stopped at the bound hands out a continuation, and the Backend keeps no cursor

- Status: Accepted
- Date: 2026-12-09

## Context

A bound needs a place to go on from ([ADR 0193](0193-a-claim-passes-over-at-most-256-entries-of-each-queue-and-says-when-it-stopped.md)). A place the Backend keeps per registration and queue starves and delays ([ADR 0196](0196-a-claim-starts-at-the-head-of-every-queue-unless-its-request-carries-a-continuation.md)).

## Decision

**What it is.** A `ClaimContinuation` is opaque text the adapter chooses and checks when it comes back. It names the registration it was handed out for and, for each queue the stopped claim read, where the claim left it: after an entry (Redis: its score and member; memory: its enqueue order) or at its end. A queue the claim did not read keeps the position the continuation it carried gave it. An entry that left the queue still places the continuation: Redis by its score, then its member among the entries of that score compared byte by byte, memory by its enqueue order.

**Where it lives.** In the answer of a claim that stopped at the bound, and in the request of the next claim of the same loop. Nothing of it is stored: no field of the registration, no expiry, no sweep. The replay record of a claim holds the answer it gave, continuation included.

**Identity and validation.** The continuation a request carries is part of the request's identity: a claim id sent again with another continuation, or with none, is a reused claim id (`Conflict`). A continuation that is garbled, was handed out for another registration, or names a queue the registration does not serve (an op it does not serve, or the queue of another group, as when the registration's lease lapsed and its `reg_id` came back with another definition), is `Invalid` before anything is written; the first send of a claim is checked, a replay of a claim already answered returns its answer.

**Rule of the sweep.** A queue a continuation says is at its end is not read again by the claims of the chain; the queues a claim read to their end are recorded so.

## Consequences

No new key, no TTL, no layout version. A continuation written by one node is read by any other, since only the request carries it.
