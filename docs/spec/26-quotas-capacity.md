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

- **Rate** (GCRA): emission interval `T = 1/rate_per_second`, tolerance `τ = T × (burst − 1)`. Stored state: theoretical arrival time `TAT`. Allow iff `now ≥ TAT − τ`; then `TAT' = max(TAT, now) + T`. On deny, `retry_after = TAT − τ − now`.
- **Concurrency**: number of non-terminal calls created under the key. A slot is taken when a new call is admitted (not on dedup attach) and released when the call becomes terminal; as a safety net, slots whose call record is missing or terminal are pruned lazily whenever the key is checked (no time-based expiry, since calls may legitimately run past their deadline while stopping).
- Checked at admission after authentication, validation and authorization, **before** the dedup claim. Rejection → `THROTTLED` with `retry_after`, no call record, no dedup record.
- Quota keys are stored hashed: `sha256(quota_name || 0x00 || key)`.

## 26.3 Modes

- `exact` (default): enforced atomically in the backend inside `admit`.
- `local`: each node enforces `limit / N` locally (N = live node count from `nodes()`, refreshed every 10 s; rate and burst divided, concurrency divided and rounded up) with no backend round trip. Approximate; opt-in for hot ops. Local concurrency slots are reserved before `admit` and released immediately if `admit` returns `Attached`/`Conflict`/`Throttled`, so dedup attaches never hold them.

## 26.4 Responder capacity and group concurrency

- **Capacity** = invocation credits (pull model, [§18.5](18-responders.md)). Ostrel only dispatches to (i.e. lets claim) registrations with credits; load follows free capacity.
- **`group_max_in_flight`**: maximum concurrent running attempts of an op in one group across all responders (protects shared downstreams). Value: op policy, overridden per group by `config.groups.overrides` (both carried in the PolicySnapshot's group-limit map, [§10.2](10-op-policy.md)). Enforced at claim time over a per-(op, group) **set of running attempts** scored by attempt-lease expiry: an attempt is added when claimed and removed by every transition that ends it ([§21.4](21-backend-redis.md)); expired members are pruned lazily, so a lost node can never leak slots.
- When every registration of the target group is at capacity or the group is at `group_max_in_flight`, the invocation waits in the queue up to its queue expiry (`wait_for_responder`, min `claim_grace`) and then ends `OVERLOADED` (retry-safe).
