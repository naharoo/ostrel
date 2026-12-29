# 22. Clustering, reapers, notifications, failure handling

## 22.1 Node model

- Stateless; any node can perform any step for any call. Node identity `node_id` is fresh per process start.
- Each node heartbeats (`node_heartbeat`) every 5 s with ttl 15 s [SD]; `nodes()` feeds the UI.

## 22.2 Reapers (active expiry)

Every node runs one reaper task per `ExpiryKind`, each looping every `housekeeping.reaper_interval` (with ±20% jitter) claiming `reaper_batch` entries. Handlers (core logic; all transitions stale-checked):

| ExpiryKind | Subject | Handler |
|---|---|---|
| `NodeLease` | node | `ack`; for every streaming call `streaming_calls_of(node)` names → `resolve(StreamInterrupted)`; publish membership refresh. Registrations of that node are left to their own leases (the responder may reconnect elsewhere). [SD] A call's own ending removes it from every node's set, so the handler deletes nothing itself ([ADR 0241](../adr/0241-the-backend-names-the-streaming-calls-of-a-node-and-a-call-leaves-every-node-in-the-step-that-ends-it.md)). |
| `Dispatch` | call still `ADMITTED` | run [§11.5](11-call-lifecycle.md) in reaper-driven mode (`dispatch`, `wait` with recheck, or pre-claim outcome → retry decision) |
| `AttemptLease` | attempt | non-current or stopping attempt → end that attempt (no retry decision, no redelivery), then apply the completion rule (pending outcome final if no live attempt remains, [§11.10](11-call-lifecycle.md) step 5); otherwise ALO: `Redeliver{queue_expires_at: deadline}` if allowed ([§13.6](13-retries-redelivery.md)) else retry decision; AMO: `RESPONDER_LOST` → retry decision (not retryable for AMO, so final) |
| `AttemptTimeout` | current, non-stopping attempt | `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` → retry decision → `Next::StopAndRetryAt` or `Next::Stop` ([§13.4](13-retries-redelivery.md)) |
| `Progress` | current, non-stopping attempt | `RESPONDER_FAILED/PROGRESS_TIMEOUT` → retry decision → `Next::StopAndRetryAt` or `Next::Stop` ([§18.7](18-responders.md)) |
| `StopGrace` | stopping attempt | attempt `GONE` (ended); completion rule ([§11.10](11-call-lifecycle.md) step 5) |
| `Queue` | invocation | if backend `now ≥ deadline` (`resolve` returns `Stale`) → `ack` only (deadline handling decides); else remove it; `OVERLOADED` (an allowed group has live regs) or `NO_RESPONDERS` → retry decision |
| `Wait` | call | if `now ≥ deadline` → `ack` only (deadline handling decides); if still WAITING: members → dispatch; none and `now < wait_until` → reschedule at `min(wait_until, now + wait_recheck_interval)`; else `NO_RESPONDERS` → retry decision |
| `RetryDue` | call/branch | run group selection (unicast; same group for branches) and `dispatch` attempt n+1; if no usable group → `NO_RESPONDERS`/`OVERLOADED` for attempt n+1 → retry decision ([§11.5](11-call-lifecycle.md)) |
| `CallDeadline` | call | [§11.9](11-call-lifecycle.md) (all non-terminal states incl. `ADMITTED`) |
| `StreamIdle` | stream call | `DEADLINE_EXCEEDED/IDLE_TIMEOUT`, responder attempt stopping |

A reaper claims under an id of its node. A claim whose answer was lost is repeated under the same id by the next pass of its kind, which returns its entries without the hold passing and does not extend the hold; a claim whose repeat is lost again, and a repeat whose entries the handling window of its first send leaves no time for, are released by their id at once and the next pass claims under a new id; a reaper that stops releases the claim of its last pass when entries were left unhandled or its answer was never read, so that they are due for any node's reaper at once; a node that died neither repeats nor releases and the hold ends its claim (ADR 0197) [SD].

"Retry decision" = [§13.3](13-retries-redelivery.md) evaluated by the core from the call record's policy snapshot, producing `Next`.

## 22.3 Sweepers (passive expiry)

Every node runs sweepers every `housekeeping.sweep_interval` (backends with `native_expiry` MAY use a 10× longer interval) for: terminal calls past `expires_at`, results, dedup records, stream channels, expired registrations (also publishes `MembershipChanged`), dead node records, revisions beyond retention, DEKs past retention, audit beyond retention, idle quota keys. Sweeping is idempotent and safe to run concurrently on all nodes.

## 22.4 Notifications and polling

Node subscriptions, made only on a Backend whose capabilities say `notifications: true`: a node never subscribes on a Backend that publishes nothing, and the polling fallbacks below carry everything ([ADR 1300](../adr/1300-the-roadmap-continues-past-m11-with-m12-the-postgres-backend.md)) :
- `Contracts`, `Membership`;
- `Node(self)`: cancel-attempt events for local sessions;
- `Queue{op, group}` and `Queue{op, "*"}` for every `(op, group)` registered by a local session;
- `Call(call_id)` for every call with a local attachment (unary waiters, stream parties), unsubscribed when done.
- [SD] **Local completion wake** ([ADR 0707](../adr/0707-a-node-that-records-a-result-wakes-its-own-parties-of-the-call-as-a-hint-beside-the-notification-and-the-poll.md)): a node that records a result for a call itself wakes its own parties of that call at once, as a hint beside the `Call` notification and the poll. It is never the guarantee: a party that is not woken, a Backend that publishes nothing and a result another node recorded are served by the notification and the poll, unchanged.

Polling fallbacks (always active, independent of notifications):
- attachments poll `call(call_id)` every `poll_interval` (1 s) [SD]; while the `Call` subscription of a party is delivering (it holds one and its Backend has not said delivery is interrupted), each read of its call that finds nothing (no answer, and no branch or progress report to send the party) doubles the wait for the next one, up to 30 s and never beyond the call's deadline or the party's own, and a notification, a delivery that resumed or was interrupted, a cancel of the party, the opening of its watch or a read that sent the party anything starts the wait again at `poll_interval` ([ADR 1221](../adr/1221-the-poll-of-a-party-whose-call-notifications-are-delivered-doubles-up-to-thirty-seconds.md)); a party without a delivering subscription polls every `poll_interval` as ever;
- registrations with credits poll `claim_invocations` every `poll_interval`;
- stream receivers poll `read` every 200 ms while they have credits to give and no notification arrived; stream senders that are blocked on credits poll `stream_state` every 200 ms [SD];
- contracts every `contracts_poll_interval`;
- AMO waiters poll `members` every `poll_interval`.

## 22.5 Clock

Expiry and deadline checks are evaluated in the backend ([§19.1](19-backend-abstraction.md) rule 4). Node-local timers (attachment deadlines, retry fast-path timers, keepalives) use the offset-corrected clock ([§11.1](11-call-lifecycle.md)) with a 100 ms grace [SD]; the authoritative transition is always the backend's. The durations of an admission (the bound of a try, the backoff of a retry, the `retry_after` of a throttle), the resubscription of the stop-notice follower, the recheck interval of the waiters of a call, the jittered ticks of the reapers and the sweepers and the checks of a token's expiry are read from and waited on through the injected `Clock` port (`now`, `sleep_until`); a manual `Clock` completes a sleeper only when it is moved to reach the sleeper's instant, in the order of the instants [SD]. The other timers of a node, the windows counted from a first send included (the claim replay window and the handling window of a reaper pass are spans of the clock's monotonic reading, `monotonic_now`), are waited on and read the same way; the few that stay on the runtime's timer, each a wait that only bounds a failure, a timing that only feeds a metric or a cadence that corrects the clock itself, are listed with their reasons in [ADR 0221](../adr/0221-the-ticks-of-the-reapers-and-the-sweepers-wait-on-the-clock-port.md) [SD].

## 22.6 Failure scenarios

| Scenario | Behaviour |
|---|---|
| Caller's node dies during a unary call | Call continues. Caller SDK reconnects to any node and attaches by call_id with remaining deadline ([§17.4](17-cancellation-detach-attach.md)). |
| Caller's node dies during a stream | Other side gets `STREAM_INTERRUPTED` (local detection or `NodeLease` reaper). Caller SDK reports the stream as interrupted. |
| Responder's node dies | Responder SDK reconnects, resumes Session ([§18.2](18-responders.md)), continues in-flight unary attempts (heartbeats re-home them), delivers results to the new node. Streams interrupted. |
| Responder process dies | Attempt leases expire → `RESPONDER_LOST` (AMO) or redelivery (ALO). Registrations expire after `lease_ttl`. |
| Responder handler deadlocks but process alive | Heartbeats continue; detected only with `progress_interval` ([§18.7](18-responders.md)), else at attempt timeout / call deadline. |
| Network partition responder↔Ostrel | Same as process death after `lease_ttl`; when it reconnects, its late results are discarded if another attempt already won (`ResultAck{accepted:false}`) and in-flight attempts report `GONE`. |
| Notification loss | Polling converges ([§22.4](22-clustering-reapers.md)). |
| Backend briefly unavailable | Admission → `UNAVAILABLE` (retry-safe, executed `NO`) only if provably not executed, else `INTERNAL/BACKEND_AMBIGUOUS` with call_id; once its recent attempts went unconfirmed a node refuses most admissions at once with `UNAVAILABLE/BACKEND_NOT_CONFIRMING`, before any Backend command ([§11.1](11-call-lifecycle.md)); readiness fails after 5 s; reapers pause; results from responders are retried by SDKs (`ResultAck{retry:true}`); heartbeats fail ⇒ leases may expire during long outages ⇒ `RESPONDER_LOST`/redelivery once back (documented). |
| One shard of a sharded Backend is unreachable | The calls of its slots fail as not executed (`UNAVAILABLE`, `executed: NO`, safe to retry); the other shards' slots are served. A shard other than the home shard: registering and renewing go on for the shards that answer, claims skip it, the node stays ready. The home shard: the node is unready (its heartbeat, contracts and members live there). A claim id whose anchor shard does not answer is refused retryable. `ostrel_backend_shard_up{shard}` and `GET /api/v1/shards` show it. |
| Redis failover (Sentinel, async replication) | Recently acknowledged writes may be lost: calls may vanish (re-attach → `NOT_FOUND`), dedup records may vanish (duplicate execution possible), quotas reset. Documented limitation; AOF + `min-replicas-to-write` reduce the window. |
| Node clock skew | No effect on call-state correctness (backend time). Token validation runs on the node's clock with only the leeway of [§25](25-auth.md) (issuer tokens: `clock_skew`, default 30 s; a client assertion's `iat`: 10 s): keep node clocks synchronised. |
| Two nodes reap the same entry | Visibility timeout + stale checks ⇒ one effective transition. |
| Node dies between `admit` and `dispatch` | `Dispatch` watchdog dispatches within `dispatch_grace` + reaper interval. |
| Handler ignores cancel / keeps heartbeating after deadline | Call stays stopping until the handler ends (strict L32/L33), or until `stop_grace` if configured ([§11.11](11-call-lifecycle.md)). |
| Network half-open between SDK and node (behind a mesh) | Application `Keepalive` frames / missing `HeartbeatAck`s trigger reconnect & re-attach/resume ([§6.6](06-deployment-runtime.md)). |

**A call survives a Redis failover if every write of it was replicated before the primary was lost** [SD]. A call whose writes were not replicated is unknown to the promoted primary: a read of it is answered `NOT_FOUND` and an attach is `REJECTED` with `NOT_FOUND`, never with a result. A call whose writes were replicated in part is the call as the promoted primary has it, from its last replicated state, and a party reads that state truthfully: a handler that ran before the write of its result was replicated runs again only where its op is at-least-once and its attempt is redelivered, or where a retry policy of the call retries it; an at-most-once op's attempt ends `RESPONDER_LOST` and its handler does not run again, as the failure table says of a lost attempt, and a result a caller was told may be gone from the call ([ADR 0549](../adr/0549-the-failover-scenarios-re-point-the-nodes-redis-address-and-promote-by-replicaof-no-one-because-the-node-follows-sentinel-but-a-scenario-cannot-order-sentinels-own-timers.md), [ADR 0550](../adr/0550-a-call-survives-a-redis-failover-when-every-write-of-it-was-replicated-before-the-primary-was-lost-and-the-failover-scenarios-read-it-after-the-nodes-reach-the-promoted-replica.md), [ADR 0555](../adr/0555-a-call-whose-writes-were-replicated-in-part-is-the-call-as-the-promoted-primary-has-it.md)).
