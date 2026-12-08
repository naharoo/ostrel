# 15. Broadcast

## 15.1 Eligibility

`dispatch: BROADCAST` only on `REQUEST_RESPONSE` ops. Callers cannot choose dispatch.

## 15.2 Membership snapshot

At dispatch, after the optional wait ([§11.5](11-call-lifecycle.md): node-driven for AT_MOST_ONCE, backend-driven for AT_LEAST_ONCE), the node (or reaper) reads `members(op)` and takes the set of groups with ≥1 live registration. One **branch** per group is created in the call record and one invocation per branch is enqueued (single atomic `dispatch(Target::Broadcast(groups))`). Groups that register later are not included. Zero groups after waiting → `NO_RESPONDERS`.

## 15.3 Branch execution

Each branch behaves like a unicast call pinned to its group: own attempts, leases, retries ([§13](13-retries-redelivery.md); the retries the Broadcast spent finding a group before its branches existed count against every branch, so a branch never exceeds `max_attempts` attempts in all), redelivery (ALO), attempt timeouts, queue expiry (`OVERLOADED`/`NO_RESPONDERS` for that branch). Branch failures never retry other branches.

## 15.4 Collect policies

| Policy | Call done when | Call outcome |
|---|---|---|
| `ALL` (default) | every branch is terminal, or the deadline passes | `OK` iff every branch is `OK`; else `INCOMPLETE` ([ADR 0031](../adr/0031-broadcast-collect-all-semantics.md)) |
| `FIRST_OK` | first branch `OK` → remaining branches are **cancelled** (reason `COLLECT_SATISFIED`: queued branches removed with outcome `CANCELLED/COLLECT_SATISFIED`, executed `NO`; running branches become stopping, [§11.10](11-call-lifecycle.md)); or all terminal; or deadline | `OK` iff some branch `OK`; else `INCOMPLETE` |
| `QUORUM(n)` | `n` branches `OK` → remaining cancelled; or impossible to reach `n` (OK + non-terminal < n) [SD early exit] → remaining cancelled; or deadline | `OK` iff ≥ n `OK`; else `INCOMPLETE` |

**At the call deadline**, every non-terminal branch gets pending outcome `DEADLINE_EXCEEDED` (queued branches terminal immediately; running ones stopping), and the call-level outcome is decided right then: `OK` if the policy is already satisfied, else `INCOMPLETE`, with all branch outcomes so far. Callers of a broadcast never receive a bare `DEADLINE_EXCEEDED` (L54).

Cancellation of remaining branches is cooperative ([§17](17-cancellation-detach-attach.md)): responders may ignore it. The call-level outcome is **decided** (and delivered to attachments as `Final`) as soon as the "done when" condition holds; the call record becomes `COMPLETED` — and the dedup record is updated/cached — once every branch is terminal ([§11.10](11-call-lifecycle.md); optionally bounded by `stop_grace`, [§11.11](11-call-lifecycle.md)). Results of branches that finish after the outcome was decided are recorded on the branch (visible in the UI) but do not change the decided outcome. The record stores `decided_outcome` (code + branch snapshot) as soon as it is decided; from then on the call is treated as **finished** for cancel (no-op returning the decided outcome), attach/`GetCall` (immediate `Final` with the decided outcome; `CallStatus.state = COMPLETED`) and dedup duplicates (receive the decided outcome), even though cleanup (stopping branches, dedup caching) completes later. Collect evaluation is a counting rule (`ok_count`, `terminal_count`, `branch_count`, `policy`, `quorum`) whose parameters the core stores on the call at dispatch; the backend applies it mechanically.

At the call deadline, non-terminal branches get `DEADLINE_EXCEEDED` and cancel requests ([§11.9](11-call-lifecycle.md) applies per branch).

**What the Backend stores** ([ADR 0108](../adr/0108-a-broadcast-is-a-call-of-branches-each-a-unicast-call-and-the-backend-counts-its-collect-policy.md)). The decided outcome fixes the call's code, `executed` (YES if any branch YES, else UNKNOWN if any UNKNOWN, else NO), `attempts` (the sum of the branches') and the results of the branches as they stand: each branch in the order of the dispatch with its outcome if it is terminal and else the outcome it takes when its attempts end, with the response of a winning `OK`. A branch cancelled by the collect ends `CANCELLED` with detail code `COLLECT_SATISFIED`. A Broadcast whose deadline comes before its dispatch ends `INCOMPLETE`, executed NO, with no branch: a Broadcast caller never gets a bare `DEADLINE_EXCEEDED`. A `QUORUM(n)` Broadcast whose membership snapshot at dispatch has fewer than `n` groups with a live registration ends `INCOMPLETE` the same way, at once: no branch is dispatched for a result that cannot count, it is not retried, and a key's Dedup Record is kept as for a Broadcast whose deadline came before its dispatch; this holds as well for a call that waits, which the `Wait` reaper or the registration wake ends at once when live groups appear but fewer than `n`; with no live group at all the call waits or ends as any call that finds none [SD] ([ADR 0129](../adr/0129-a-quorum-the-membership-snapshot-cannot-reach-ends-the-broadcast-incomplete-at-dispatch.md)). The `max_cached_result_bytes` limit is compared with what the results of the decided snapshot count together.

## 15.5 Delivery to callers

- gRPC: the caller receives one `BranchResult{group, outcome, payload}` frame per branch, then a `Final` frame with the call-level outcome and **all** branch outcomes. Exactly one frame is sent for every branch `Final` carries, and only to a caller that lists `broadcast`: a branch that became terminal before the call-level outcome was decided is sent as it ends, and once the outcome is decided every branch of the decided snapshot not yet sent follows, in the order of the dispatch and equal to its entry in `Final`, immediately before `Final` ([ADR 0144](../adr/0144-a-caller-is-sent-one-branch-frame-for-every-branch-of-a-broadcast-and-then-the-final-frame.md)). A `Final` that ends the call by a give-up (the caller's own deadline) or a refusal carries no branch and no frame of its wake precedes it, while the frames already sent stay sent [SD]. SDKs expose a stream of branch results and `collect()` ([§30.5](30-sdks-codegen.md)).
- HTTP: SSE (`event: branch` per branch, `event: final`) or, with `Accept: application/json`, one JSON document with the call outcome and the branch array ([§24.4](24-edge-http.md)).

## 15.6 Dedup

The dedup record covers the whole broadcast. When the decided outcome is `OK` or `INCOMPLETE`, on completion it caches the **decided snapshot** — the call-level outcome and branch outcomes/results exactly as delivered to the original caller in `Final` (size limit applies to the sum); branch results that arrive after the decision are visible in the UI only. A duplicate receives the same set as the original caller. A broadcast whose decided outcome is `CANCELLED` ([§17.3](17-cancellation-detach-attach.md) step 5) releases the dedup record when it completes — even if some branch later returns `OK` (the decided outcome is fixed, [§15.4](15-broadcast.md); unlike unicast cancels, no late result is cached).
