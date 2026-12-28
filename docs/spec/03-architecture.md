# 3. Architecture

## 3.1 Component overview

```
                    ┌──────────────────────────── Ostrel node (stateless) ────────────────────────────┐
 Callers ──gRPC────▶│ Listener(grpc)  ┐                                                              │
 (internal)         │                 │   ┌──────────┐  ┌──────────┐  ┌───────────┐  ┌───────────┐  │
 Callers ──HTTP/SSE▶│ Listener(http)  ├──▶│  Auth    │─▶│ Registry │─▶│ Call core │─▶│  Backend  │──┼──▶ Redis
 (external)         │                 │   │ (Client/ │  │ (pools,  │  │ (policy,  │  │  adapter  │  │   (or memory)
 Responders ─gRPC──▶│ Session handler ┘   │ User/CEL)│  │ CEL)     │  │ dedup,    │  └───────────┘  │
                    │                     └──────────┘  └──────────┘  │ retries,  │        ▲         │
                    │                                                 │ broadcast,│        │         │
                    │  Reapers & sweepers (every node) ───────────────▶│ streams)  │────────┘         │
                    │                                                 └───────────┘                  │
                    │  Control port: Admin API · UI · MCP · /oauth2 (also on data listeners)          │
                    │  Ops port: /livez /readyz /metrics                                              │
                    └──────────────────────────────────────────────────────────────────────────────────┘
```

## 3.2 Request flow — unicast request-response (happy path)

1. The caller SDK opens an `Invoke` stream on a gRPC listener, authenticated with its client access token, and sends a `CallHeader` frame with the op, payload and options.
2. The node authenticates the client token ([§25.2](25-auth.md)) and, if present, the on-behalf-of user token ([§25.3](25-auth.md)), resolves attributes and the tenant.
3. The node resolves the op in the Registry (latest revision of its contract), checks deprecation and visibility for this listener, decodes and validates the payload, evaluates `authz.call` (CEL).
4. The node snapshots the Op Policy, applies caller tightening ([§10.3](10-op-policy.md)), computes the deadline.
5. The node calls `backend.admit()` — atomically: quota checks, dedup claim, call record creation ([§19.3](19-backend-abstraction.md)). Result: `Admitted`, `Attached`, `Conflict` or `Throttled`.
6. If admitted: the node checks membership, selects a group ([§11.4](11-call-lifecycle.md)), waits for a responder if configured, and calls `backend.dispatch()`.
7. The backend enqueues the invocation for the group and notifies nodes holding sessions registered for that op/group.
8. A node holding a responder session with free credits calls `backend.claim_invocations()`, receives the invocation (assigned to that registration, with an attempt lease), and pushes an `Invocation` frame over the Session.
9. The responder SDK runs the handler; heartbeats renew the attempt lease; optional progress.
10. The responder sends a `Result` frame (to whatever node it is connected to now). That node calls `backend.complete()` (first-wins), which records the outcome and result, releases quota slots, updates the dedup record, and notifies the nodes watching the call.
11. The caller's node receives the notification (or polls), reads the call record, and sends the `Final` frame to the caller.

## 3.3 State ownership

- **Nodes** own only: live client connections, in-memory caches (contracts, JWKS, DEKs), local timers, and the in-memory wait for responders of at-most-once calls ([§11.5](11-call-lifecycle.md)).
- **Backend** owns everything shared: contracts, node records, registrations, leases, call records, attempt assignments, dedup records, quota counters, queues, stream channels, wrapped DEKs, audit records.
- **Cluster config file** owns: defaults and caps, listeners, issuers, client registry, ownership, quotas, tenancy, key provider settings. It is read at startup only.

## 3.4 Key architectural rules

- R1. Calls are addressed by `call_id`, never by connection. Any node can serve any step of any call.
- R2. Nodes never talk to each other directly. All coordination goes through the backend (state + notifications).
- R3. Notifications are hints. Every waiting component also polls ([§22.4](22-clustering-reapers.md)) and MUST converge without notifications.
- R4. Time comparisons for expiry happen inside the backend using the backend's clock ([§19.2](19-backend-abstraction.md)). With more than one shard each shard has its own clock: a time is stamped on the shard that stores it, from a duration, or derived from a time that same shard returned, and no transition compares times read from two shards.
- R5. The core owns policy; the backend owns state.
- R6. Every request is fully authenticated, authorized and validated before any backend write except rate-limit accounting.
