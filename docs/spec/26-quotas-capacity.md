# 26. Quotas & capacity

## 26.1 Caller quotas

Defined in cluster config (applied by op glob) and/or in the op's IDL `quotas`. All matching quotas apply (stacking); all must pass.

```yaml
quotas:
  - name: tenant-rate
    ops: ["acme.*"]                 # OpId globs
    kind: rate
    key: "tenant"                   # CEL string; "" → quota not applied for this call [SD]
    rate_per_second: 100
    burst: 200
    mode: exact                     # exact | local
  - name: user-reports-concurrency
    ops: ["acme.reports.v1.Reports/*"]
    kind: concurrency
    key: "user.subject"
    max_in_flight: 5
```

## 26.2 Semantics

- **Rate** (GCRA): emission interval `T = 1/rate_per_second`, tolerance `τ = T × (burst − 1)`. Stored state: theoretical arrival time `TAT`. Allow iff `now ≥ TAT − τ`; then `TAT' = max(TAT, now) + T`. On deny, `retry_after = TAT − τ − now`. Times are whole microseconds of the Backend's clock [SD]: `T` is rounded **up** to a whole microsecond, so a key is never admitted faster than its rate, a rate above one call per microsecond and a burst that spans more than a year are refused as `Invalid`, and a state with `TAT ≤ now` is as good as none and may be deleted.
- **Concurrency**: number of non-terminal calls created under the key. A slot is taken when a new call is admitted (not on dedup attach) and released when the call becomes terminal. A slot counts only while its call record exists and is not terminal, so it is released by the call ending, whichever transition ends it, and a slot of a missing or terminal call is pruned lazily whenever the key is checked and by the `Quotas` sweep (no time-based expiry, since calls may legitimately run past their deadline while stopping). A call whose attempt is stopping is not terminal and keeps its slot. A refusal by a full key has no time to wait for, so its `retry_after` is zero [SD].
- Checked at admission after authentication, validation and authorization. Rate quotas are checked **before** the dedup lookup, so an attach and a conflict consume rate; concurrency quotas **after** it, so only a call that is new takes a slot. Every check is made before anything is written: rejection → `THROTTLED` with `retry_after`, no call record, no dedup record, no deadline entry, and neither rate nor slot consumed by any of the call's quotas, including those checked before the refusing one. Rejection names the quota that refused. A call id sent again after its admission was made, or its attach answered, consumes nothing a second time. Quota terms that cannot be enforced (a rate that is not above zero, a zero burst or limit, a quota named twice for one key) are `Invalid` and consume nothing.
- Quota keys are stored hashed: `sha256(quota_name || 0x00 || key)`. The cluster's quotas are shared by the ops they apply to, so a cluster quota is counted once whatever op a call is for; an op's own quota is counted under its op, its `quota_name` for the hash being a domain tag and length-prefixed parts (`o<len(op_id)>:<op_id><len(name)>:<name>` for an op's own quota, `c<len(name)>:<name>` for a cluster's), so two ops that name their quotas alike never share a counter, and no name or key can make an op's quota a cluster's [SD].

## 26.3 Modes

- `exact` (default): enforced atomically in the backend inside `admit`.
- `local`: each node enforces `limit / N` locally (N = live node count from `nodes()`, read when an admission needs it and never more than 10 s old, one while none has been read; rate divided, burst divided and rounded down to at least one per node, concurrency divided and rounded up [SD]) with no backend round trip. A node's memory holds the state, so a restart forgets it. Approximate; opt-in for hot ops. The cluster is held to at most the quota's burst, except where the burst is smaller than N and every node admits one, to at most the concurrency limit plus what rounding up adds, and to more of either while N is stale. A share a node cannot hold ends the call `REJECTED/POLICY_INVALID`. Local concurrency slots are reserved before `admit` and released immediately if `admit` returns `Attached`/`Conflict`/`Throttled`, so dedup attaches never hold them; a call a full share would refuse, whose key names a Dedup Record the node can read, reaches `admit` with its rates reserved and no slot, so a duplicate of a running call is attached or in conflict, never `THROTTLED` by concurrency (a record that expires between the node's read and `admit` lets that call run without a slot of its own); a slot whose `admit` is still in flight is never released by pruning. A local slot counts while its call exists and is not terminal, which a node learns by reading the call when the quota is at its limit, and never by time.

## 26.4 Responder capacity and group concurrency

- **Capacity** = invocation credits (pull model, [§18.5](18-responders.md)). Ostrel only dispatches to (i.e. lets claim) registrations with credits; load follows free capacity.
- **`group_max_in_flight`**: maximum concurrent running attempts of an op in one group across all responders (protects shared downstreams). Value: op policy, overridden per group by `config.groups.overrides` (both carried in the PolicySnapshot's group-limit map, [§10.2](10-op-policy.md)). Enforced at claim time over a per-(op, group) **set of running attempts** scored by attempt-lease expiry: an attempt is added when claimed and removed by every transition that ends it ([§21.4](21-backend-redis.md)); expired members are pruned lazily, so a lost node can never leak slots. The Backend reads the limit from the claimed call's own policy snapshot, for the group that claims: the group's override, else the default, else none; a limit of zero cannot be enforced and is `Invalid` at `admit`. A claim takes an invocation only while the set holds fewer attempts than the limit and enters the attempt in the same step, so parallel claimers never pass it; an invocation taken from the unassigned queue counts against the group that claims it. A stopping attempt holds its place until it ends, as [§13.5](13-retries-redelivery.md) holds its dedup record and quota slots. An attempt counts while it is live and its lease has not passed, and a member of a call that is missing, terminal or expired counts for nothing, so no sweep is needed ([ADR 0107](../adr/0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md)); there is no sweep kind for it. Every end of a Broadcast's branch's attempt gives its place back like any other, and a branch the Collect Policy is stopping holds its place until it ends ([§15](15-broadcast.md), [ADR 0108](../adr/0108-a-broadcast-is-a-call-of-branches-each-a-unicast-call-and-the-backend-counts-its-collect-policy.md)).
- When every registration of the target group is at capacity or the group is at `group_max_in_flight`, the invocation waits in the queue up to its queue expiry and then ends `OVERLOADED` (retry-safe); [§11.5](11-call-lifecycle.md) says how the queue expiry is set, and when an attempt ends `OVERLOADED` at dispatch instead. Selection prefers a group that advertises credits and whose running attempts, as `members` reports them, are under the call's `group_max_in_flight`, and falls back to every live group when none is: both reads are approximate and the claim re-checks the credits and the limit exactly. A group at its limit that advertises credit is queued; an advertised zero ends an attempt with no wait left `OVERLOADED` at dispatch, as §11.5 says ([ADR 0119](../adr/0119-selection-weighs-a-groups-room-a-foreign-resume-is-refused-and-a-session-takes-over-only-the-attempts-of-its-registrations.md)) [SD].
