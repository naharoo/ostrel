# 21. Redis backend (`ostrel-backend-redis`)

## 21.1 Supported deployments

- Redis OSS ≥ 7.0 or Valkey ≥ 7.2 [SD], standalone primary (with replicas) or Sentinel-managed. TLS and ACL users supported.
- **Redis Cluster is not supported in v1** ([ADR 0029](../adr/0029-redis-cluster-and-multi-region.md)); if needed it becomes a separate backend kind (e.g. `redis-cluster`) behind the same trait and conformance suite: atomic transitions touch keys of different kinds (call record, dedup record, quota keys, queues, expiry indexes) that cannot share one hash slot in general. A future version may support Cluster by hash-tagging all per-tenant state with `{tenant}` and embedding the slot tag in `call_id`; group-level counters would then need separate handling.
- Startup checks: `maxmemory-policy` MUST be `noeviction` (eviction silently breaks correctness) — if `CONFIG GET` is permitted and the policy differs, refuse to start; if not permitted (managed Redis), log a WARN [SD]. Persistence (AOF `everysec` recommended) is the operator's choice; document data-loss implications (§22.6).
- Connection: one multiplexed command connection pool (`pool_size`), one pub/sub connection; RESP3 when available.

## 21.2 Scripts and time

- Every state transition is a Lua script loaded with `SCRIPT LOAD` at startup and invoked with `EVALSHA` (reload on `NOSCRIPT`). Scripts obtain time with `redis.call('TIME')` (converted to µs) — never from node arguments (except under the `test-clock` feature).
- Scripts use `cjson`/`cmsgpack` for structured fields. Opaque blobs (policy snapshot, payloads, forward attributes) are stored as binary fields that scripts never parse.
- Scripts PUBLISH notifications inside the script (atomic with the transition).
- Script list (one per mutating trait method): `put_revision`, `delete_contract`, `node_heartbeat`, `register`, `renew`, `deregister`, `admit`, `wait`, `dispatch`, `claim`, `complete`, `resolve`, `progress`, `cancel`, `grant`, `append`, `claim_expired`, `ack_expired`, `put_dek`, `sweep_*`.

## 21.3 Key schema

`P` = `backend.redis.key_prefix` (default `ostrel:`). Full table in Appendix D. Summary:

| Key | Type | Content |
|---|---|---|
| `P meta:layout` | string | layout version (written by `migrate`) |
| `P contracts:seq` | string | global change sequence |
| `P contracts:log` | zset | member `pkg` → score = seq of its latest change |
| `P contract:{pkg}` | hash | `latest` (the last revision number written, kept after deletion), `deleted` (`1` once deleted), per-revision fields `rev:{n}:hash`, `rev:{n}:meta` (JSON of text fields `pushed_by`, `pushed_at`, `forced`, `change_summary`) [SD] |
| `P contract:{pkg}:blob:{n}` | string | canonical descriptor set bytes |
| `P nodes` | zset | node_id → lease expires_at |
| `P node:{id}` | hash | NodeInfo: `version`, `started_at` |
| `P reg:{reg_id}` | hash | session, node, group, ops (json), capacity, advertised_credits, labels (json), lease_ttl (µs) [SD], expires_at |
| `P regs` | zset | every `reg_id`, all scored 0, for listing registrations in `reg_id` order [SD] |
| `P members:{op}` | zset | `group\x1freg_id` → lease expires_at |
| `P q:{op}:{group}` | zset | member `inv_id` → score = enqueue time in µs (≤ 2^53, exact as a double); FIFO ties broken by member (inv_id contains a per-node monotonic counter); group `*` = unassigned |
| `P inv:{inv_id}` | hash | call_id, branch, attempt, avoid_session, allowed_groups (optional), enqueued_at, expires_at |
| `P ginflight:{op}:{group}` | zset | member `call_id|branch|attempt` → score = attempt lease expires_at; group concurrency = `ZCARD` after pruning expired members |
| `P claim:{claim_id}` | string | claimed invocation ids (for idempotent claim replay), TTL 60 s |
| `P admit:{call_id}` | string | admission result of state-changing `admit`s (Admitted, Attached, Conflict) for idempotent replay, TTL 5 min [SD]. `Throttled` is **not** cached (it changes nothing, so re-evaluation is safe and lets in-memory THROTTLED retries with the same call_id succeed once quota frees) |
| `P call:{call_id}` | hash | scalar fields used by scripts (state, deadline, cancel, current attempt per branch, attempt json per `att:{branch}:{n}`, outcome json, dedup key, quota slot keys json, caller_node, expires_at) + opaque `init` blob |
| `P call:{call_id}:result` | string | stored result (maybe encrypted) |
| `P call:{call_id}:s:up` / `:s:down` | stream | stream items with explicit IDs `0-<seq>`; grants in call hash |
| `P calls:active` | zset | call_id → admitted_at (control plane listing) |
| `P calls:done` | zset | call_id → completed_at |
| `P calls:node:{node_id}` | set | streaming call ids with a party on that node: `admit` adds the caller node (streaming ops), `claim` and `progress` (re-home) add the responder's node, the call's terminal transition removes it from both, the `NodeLease` handler deletes the set after processing |
| `P dedup:{op}:{scope_hash}:{key_hash}` | hash | call_id, request_hash, state, cached, admitted_at, expires_at; an `IN_FLIGHT` record whose call record is missing is treated as absent |
| `P quota:rate:{name}:{key_hash}` | string | GCRA theoretical arrival time |
| `P quota:conc:{name}:{key_hash}` | zset | member call_id → score admitted_at; members whose call record is missing or terminal are pruned lazily (no time-based expiry, because calls may legitimately outlive their deadline while stopping) |
| `P exp:{kind}` | zset | expiry id → expires_at (or claim visibility time); the id names the subject: node id, call id, `call_id|branch` or `call_id|branch|attempt` [SD] |
| `P dek:{dek_id}` | hash | wrapped key, provider, key ref, created_at, expires_at |
| `P audit` | stream | audit events (`XADD * MINID ~`) |

Notifications are published on the channel `P` + the channel name (`P contracts`, `P call:{call_id}`, …) as a JSON object of text fields tagged by `event` [SD]. Scripts hold times and sequences as Lua numbers, so the Redis Backend's time range ends at 2^53 µs and its contracts sequence at 2^53 [SD].

Native TTLs (`PEXPIREAT`) are set on: terminal call records/results/streams, completed dedup records, rate keys, DEKs, node/reg hashes — always in addition to explicit `expires_at` and lazy checks (L79). `members:{op}` entries are pruned lazily with `ZREMRANGEBYSCORE … -inf now` inside scripts that read them; `quota:conc:*` entries are **not** pruned by time — only by call state (missing/terminal), as described for `admit` and the `Quotas` sweeper.

## 21.4 Script semantics (key steps)

- **admit**: (0) if `admit:{call_id}` exists, return the stored admission result (idempotent replay of `Admitted`/`Attached`/`Conflict`). Every exit path below except `Throttled` stores its result in `admit:{call_id}`. (1) for each EXACT rate quota: GCRA check on `quota:rate`; on failure return `Throttled{quota, retry_after}` (no mutation). (2) dedup lookup: read `dedup:*`; treat as absent if expired or if `IN_FLIGHT` and its `call:{id}` is missing; if present → compare request hash → commit rate quotas → return `Attached` / `Conflict`. (3) new call only: for each concurrency quota require `ZCARD < max_in_flight`; only if the set is at the limit, check the 32 oldest members [SD] and remove those whose call is missing/terminal, then re-check; else return `Throttled` (no mutation). The sweeper prunes the rest (`SweepKind::Quotas`). (4) commit: rate TAT updates; create `IN_FLIGHT` dedup record (if idempotent); create `call:{id}` hash with state `ADMITTED`, the admission result, and scalar fields `stop_grace`, `group_limits`; add to `calls:active`; add `exp:CallDeadline` and `exp:Dispatch` (admitted_at + dispatch_grace); `ZADD` concurrency slots; store slot keys on the call; for streaming ops `SADD calls:node:{caller_node}`.
- **dispatch**: precondition (per branch): call not terminal and not cancelled; each target branch ∈ {ADMITTED, WAITING, BACKOFF}; for each target create `inv:{id}`, `ZADD q:{op}:{group}`, `ZADD exp:Queue`; set branch state QUEUED and `current_attempt`; store the `CollectRule` (broadcast, first dispatch); remove `exp:Dispatch`/`exp:Wait`/`exp:RetryDue` entries of the call/branch; PUBLISH `Enqueued`.
- **claim**: if `claim:{claim_id}` exists, return those invocations (replay). Otherwise for each `(op, group)` of the registration (rotating start) plus `q:{op}:*`: `ZRANGE` first 32 [SD scan window]; for each candidate: if its call/branch is terminal or cancelled, or `inv.attempt ≠ current_attempt` → delete `inv` and its queue/expiry entries (stale) and continue; skip expired (`expires_at ≤ now` → leave for the `Queue` reaper); skip `avoid_session == session` if younger than 1 s; skip if `allowed_groups` is set and excludes the registration's group; read the limit for the registration's group from the candidate call's `group_limits` (per-group value, else default, else unlimited), prune `ginflight:{op}:{group}` (`ZREMRANGEBYSCORE -inf now`) and skip the candidate when `ZCARD ≥ limit`; claim: `ZREM` queue, `ZREM exp:Queue`, `DEL inv`, `ZADD ginflight member lease_expires_at`, write attempt `att:{branch}:{n}` with reg/session/node/lease, branch state RUNNING, `ZADD exp:AttemptLease` (+ AttemptTimeout, Progress); collect invocation data (payload read from the call's init blob). Up to `max` invocations; store `claim:{claim_id}`.
- **complete**: apply §13.5 using `current_attempt` and the attempt's `stopping` marker. Any effect that **ends an attempt** (win, retry, non-current failure, stop completion) removes its `ginflight` member and its AttemptLease/AttemptTimeout/Progress/StopGrace entries. When a **branch** becomes terminal: delete its queued `inv` entries (and queue/expiry members); update collect counters; if the decided outcome is reached (§15.4), mark remaining branches: queued ones → terminal `CANCELLED/COLLECT_SATISFIED`, running ones → stopping + `CancelAttempt` notifications. When the **call** becomes terminal (all branches terminal): update the dedup record per §14.6 (cache when size ≤ limit — size passed by node), release concurrency quota slots, delete the request payload and forward blob (§27.5), remove all remaining queue/expiry entries of the call, `ZREM calls:active`, `ZADD calls:done`, set native TTL, PUBLISH `CallChanged`. If `next = RetryAt(ts)`: attempt outcome recorded, branch → BACKOFF, `ZADD exp:RetryDue`.
- **resolve**: same structure as complete for node/reaper outcomes; `Redeliver` immediately enqueues attempt+1 in the same group; `Stop` marks the attempt stopping and sets the branch's pending outcome; `StopAndRetryAt` marks the attempt stopping, advances `current_attempt`, sets BACKOFF and `exp:RetryDue`; `StopGrace` added when the call's `stop_grace` is set. After **every** attempt end (in `complete` or `resolve`, current or not): if the branch has a pending outcome and no live attempt remains → the pending outcome becomes final.
- **cancel**: if terminal or (broadcast) decided → return outcome. For **every non-terminal branch**: delete its queued invocations and its `RetryDue`/`Wait` entries; if it has no live attempt → terminal `CANCELLED` (executed per §12.5); otherwise mark each live non-stopping attempt stopping (`exp:StopGrace` if `stop_grace` set) and set pending outcome `CANCELLED` **unless a pending outcome is already set** (first pending outcome wins, §11.10 step 4b). If no live attempt remains anywhere → COMPLETED(CANCELLED) with dedup release. For broadcast also set `decided_outcome = CANCELLED` with the branch snapshot. Set `cancel`, PUBLISH `CancelAttempt` to each live attempt's node and `CallChanged`.
- **progress**: for each attempt ref: if the attempt is live (claimed, not ended) and its call is not terminal → update lease (and its `ginflight` score), node/session (and `SADD calls:node:{node}` for streaming calls when re-homed); **only if the heartbeat entry carries a progress report** (from `ctx.progress`) record it and re-arm the `Progress` expiry — and only if the attempt is not stopping (automatic heartbeats never re-arm it, §18.7) → return `CANCEL_REQUESTED{reason}` if the attempt is stopping, else `RUNNING` (this holds for non-current attempts too); otherwise `GONE`.
- **append**: check call non-terminal, channel not closed, `seq == last+1` (or identical duplicate → Duplicate), grant (`seq ≤ granted_seq`, bytes) → `XADD key 0-<seq> …`; update cum bytes, `ZADD exp:StreamIdle now+idle`; PUBLISH `StreamActivity`.

## 21.5 Operational notes

- Memory sizing: dominated by queued/in-flight payloads, cached results (dedup), and stream windows. Document a sizing formula in the ops guide [SD].
- ACL: Redis applies ACLs to commands executed inside scripts, so the Ostrel user needs every command its scripts call. Recommended rule [SD] (ACL rules apply left to right): `on >password ~P* &P* +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get` (the last is optional; without it the `noeviction` check is skipped with a warning). `&P*` grants the pub/sub channels (Redis 7 defaults to no channel access).
