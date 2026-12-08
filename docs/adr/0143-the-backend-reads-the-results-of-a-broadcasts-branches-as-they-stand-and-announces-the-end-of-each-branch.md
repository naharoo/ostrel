# 0143. The Backend reads the results of a Broadcast's branches as they stand and announces the end of each branch

- Status: Accepted
- Date: 2026-12-07

## Context

A caller of a Broadcast is sent one `BranchResult{group, outcome, payload}` per branch as it becomes terminal, then `Final` ([§15.5](../spec/15-broadcast.md)). A `BranchResult` carries the branch's response. While a Broadcast runs, the port gave no read of an ended branch's response: the call record holds a branch's outcome and no response, and `result` answers only once the call is completed.

The premise was checked in both adapters. The memory adapter keeps the winning result on the branch; the Redis adapter keeps `br:{branch}:payload` and `br:{branch}:size` on the call hash from the moment the branch ends, and `dec:{branch}` and `decp:{branch}` once the outcome is decided. The data exists and only the read refuses, so no second write path is needed.

A branch that ends while the others run leaves the call's own state as it was (`RUNNING`), and both adapters announced `CallChanged` only when the state changed. A party watching the call would learn of the branch at its next poll.

## Decision

- The port gains one read, `branch_results(call_id, excluded) -> Option<Vec<BranchResult>>`, where `excluded` is the set of groups the reader already has: they are left out of the answer, a group the call lacks is ignored, and the others keep their order, so the excluded groups added back are the whole. A wake on which nothing new ended then moves no response bytes, and the bytes a watcher reads over a Broadcast's life are those of each branch once; `result` is not widened, because it says what a completed call keeps and its `None` is the `RESULT_EXPIRED` of a finished call.
  - Before the outcome is decided: the branches that are terminal, in the order of the dispatch, each with its own outcome and, for a winning `OK`, its response. A branch that is queued, running, or backing off for a retry is not terminal and is not reported; a branch that retried is reported once with its final outcome.
  - From the decision on: the snapshot the decision fixed, with every branch as it stood, which a result that arrives later does not change and which is what `Final` carries.
  - A call that is not a dispatched Broadcast reports no branch (`Some` of an empty list); a call that is unknown or has expired is `None`.
  - The `max_cached_result_bytes` limit applies to what the Dedup Record caches, not to this read: the branches keep their responses whatever their size.
- A transition that ends a branch of a Broadcast announces `CallChanged` on the call's channel even when the call's state does not change, as a progress report does. The notification belongs to the Backend's transition, in both adapters, so the core has one notification path and no faster polling.
- The transition that decides a Broadcast's outcome announces `CallChanged` once too, whether or not a branch ended in it: a deadline or a cancel that stops every running branch decides the outcome, and `branch_results` switches to the decided snapshot, with no state change and no branch end to announce it. Never twice for one transition. A `progress` call (a heartbeat) that records reports for several attempts of one Broadcast announces the call once, not once per report: the entries of one call are one change of what a watcher reads.

## Consequences

The core can give a party each branch as it ends from the watch of the call it already has. Every implementer of the port carries one more method; the fault-injection list of the conformance suite covers it. Conformance F232 to F237 pin the read and the notification for both adapters.
