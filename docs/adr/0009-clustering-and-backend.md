# 0009. Clustering and Backend

- Status: Accepted. Redis Cluster and multi-region scope decided in [0029](0029-redis-cluster-and-multi-region.md)
- Date: 2026-12-03

## Context

Ostrel runs as several Nodes that must agree on calls, registrations, leases and contracts without a consensus protocol of their own. This decision makes the Backend the single shared brain, defines how Nodes stay stateless, how expiry works on Backends without native TTL, and fixes the shape of the Backend trait. These items come from the former ledger section "Clustering & state".

## Decision

- **L71.** Stateless pods: k8s Deployment + HPA; nodes hold only live connections; backend is shared brain; no gossip/consensus.
- **L72.** Backend adapter is used for state as well as brokering; state backend configurable (not always Redis).
- **L73.** In-memory backend = exactly one replica, dev/tests only.
- **L74.** Calls addressed by call_id; call state + result in backend with TTL; responders whose node dies reconnect to any node and submit result with call_id; callers re-attach by call_id (SDK transparent).
- **L75.** Responder heartbeats per in-flight call (e.g. every 10s); stop → RESPONDER_LOST after grace (or redelivery for ALO).
- **L76.** Drain on SIGTERM: stop accepting, tell clients to move (GOAWAY / SSE reconnect event), exit; in-flight unary calls carry on via re-attach.
- **L77.** Re-attach only for unary; streams break on gateway loss.
- **L78.** Long-running ops (e.g. 30 min+) MUST be supported by transport/backend/edge; configured via op timeout in IDL. Keepalives at every layer; Linkerd/ingress timeouts above max op timeout.
- **L79.** Expiry design for backends without TTL: explicit `expires_at` on every expiring record; lazy expiry on read; active expiry via reapers over expiry index with atomic claims (Redis sorted set; Postgres indexed column + SKIP LOCKED); passive cleanup via backend `sweep(kind, batch)` (native TTL just optimization; capability `native_expiry`); time from backend clock (Lua `TIME`, Postgres `now()`); wake-ups via notify capability with polling fallback; conformance suite on controllable clock.
- **L80.** Backend trait = semantic, atomic operations (one atomic state transition per method), not low-level primitives. Rules: atomic & idempotent where retried; core owns policy, backend owns state (never interprets CEL/retries/timeouts); notifications are hints never truth; capabilities degrade gracefully, never change semantics; conformance suite is the contract with injected clock & fault injection.
- **L81.** Trait method set (as proposed): capabilities, now, put_revision, contracts, node_heartbeat, register, renew, deregister, members, admit (atomic quotas + dedup claim + call record → Admitted|Attached|Conflict|Throttled), dispatch(Target Group|Broadcast(snapshot)), claim_invocations(reg, credits) (pull; assigns + leases), complete (first-wins, frees quota), progress (returns cancel flag), cancel(CallSelector, reason), call(id), append/read (streams), claim_expired(kind,batch), sweep(kind,batch), subscribe/notify.

## Consequences

- Nodes scale horizontally and can be killed at any time; the Backend's availability and latency bound Ostrel's.
- Every state transition is one atomic Backend method, so the Redis adapter needs Lua scripts and each new Backend must provide equivalent atomicity.
- The conformance suite, run on a controllable clock with fault injection, is the only definition of a correct adapter.
- The Backend trait is broad by design; this is accepted in [0024](0024-solid-and-dry.md) as a deliberate exception to narrow interfaces.
- Long-running calls require keepalive and timeout configuration outside Ostrel (mesh, ingress), which operators must get right.
- The in-memory Backend cannot be used for multi-replica deployments.
