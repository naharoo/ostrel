# 0131. A node moves its own clock before the time its scripts hand the Backend

- Status: Accepted. Amends [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md). Amended by [0177](0177-a-cluster-on-a-manual-clock-can-stand-still-between-its-advances.md)
- Date: 2026-12-07

## Context

[ADR 0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md) makes an advance of the manual clock reach every node before `Cluster::advance_clock` returns. It says nothing of the instants between the write of the offset file and that return, and there a node was wrong. The clock its scripts hand the Backend read the file on every call, so it moved at the write. The node's own clock, the offset between its local time and Backend time, moved only when the forced read of Backend time finished, a few milliseconds later.

A reaper that claimed in that gap found an entry due in the moved time and handled it with the node's clock still in the time before the move. The `RetryDue` reaper dispatched a retry whose queue expiry was `claim_grace` after the old time, ten minutes in the Backend's past, and the `Queue` reaper ended it `OVERLOADED`, executed `NO`, before a responder claimed it. `retries::a_retry_after_no_responders_waits_for_the_lower_bound_of_its_backoff_and_is_dispatched_by_the_upper` failed so on `master`; under load a sibling scenario showed a retry queued for a responder advertising a credit and expired 0.77 s later against a claim grace of 2 s.

Production has no such gap: Backend time is Redis `TIME` and never jumps against a node's clock.

## Decision

**Each node process takes an advance up itself, its own clock first.** The clock the suite's node binary installs for its scripts no longer reads the offset file when it is asked the time. It starts at the offset the file holds and moves only when the process's follower thread tells it to. On a move of the file the thread does three things in order:

1. it raises a floor under the offset of every node clock of the process (`node_clock::forced_refresh::raise_offset_floor`, behind the `test-clock` feature of `ostrel-core`), so the node reads Backend time at least the new offset ahead of its local time at once, with no read of the Backend;
2. it moves the script clock to the new offset;
3. it requests the forced read of Backend time and acknowledges the offset once the read covered the request, as ADR 0110 says.

The floor is never lowered, and a read of the Backend that finds a larger offset takes over.

**The invariant.** In one node process, Backend time as the node computes it is never behind the time its scripts hand the Backend. Between steps 1 and 2 it is ahead by the advance; an instant computed there (a queue expiry, a deadline) is in the new time, which is the time the Backend compares it against from step 2 on.

**Between processes** the move is not simultaneous: for a few milliseconds one node's scripts are in the new time and another's in the old. Each is consistent with itself, so a node still in the old time claims nothing that is due only in the new one. What ADR 0110 promises at the return of `advance_clock` is unchanged.

## Consequences

A scenario whose advance makes an entry due no longer depends on which side of the forced read a reaper fires.

`forced_refresh` gains one function and `NodeClock` one comparison under `test-clock`; without the feature the offset is what the node read, as before. The floor assumes what the suite's node binary guarantees: the node's local clock and the script clock are both the system clock, so the offset between them is the offset of the file.

What is in flight across an advance is as before: an invocation queued with a claim grace of real seconds just before an advance of minutes is expired by it, and a lease shorter than the advance ends.

The order of the three steps is not pinned by a unit test: it is three calls in a thread of the node binary, and only a reaper firing between them can tell. The scenarios are its test; the failure was reproduced under load before the change.

## Alternatives considered

- **The harness writes the advance in two phases**, the node clocks first and the script clock once every node acknowledged. Rejected: a second file and a second acknowledgement for a property each process can keep by itself.
- **A lock that holds a node's reads of Backend time during the gap.** Rejected: the read is synchronous and is taken on the runtime the forced read itself runs on.
- **The node's local clock is the manual one.** Rejected by ADR 0110: it ages the access tokens.
- **Scenarios wait for the retry by a longer claim grace.** Rejected: a margin, and the expiry is ten minutes in the past whatever the grace.
