# 1. Product overview

## 1.1 What Ostrel is

Ostrel is an RPC gateway written in Rust. Clients connect to Ostrel over durable connections and play one or both of two roles:

- **Callers** invoke *operations* by name (e.g. `acme.orders.v1.Orders/Create`). A caller never knows which process will serve its call.
- **Responders** register to serve operations, in a named *group*. Ostrel load-balances calls among the responders of a group, and can broadcast a call to one responder in every group.

Between callers and responders, Ostrel enforces:

- schema validation against protobuf contracts held in its built-in **Registry**;
- per-operation policy: timeouts (seconds to hours), delivery guarantees, retries, deduplication, quotas, stream flow control;
- authentication of workloads (Ostrel is an OAuth 2.0 authorization server for its clients) and of end users (Ostrel is a resource server for external OIDC issuers), and CEL-based authorization per operation;
- observability (OpenTelemetry traces, structured logs, Prometheus metrics, audit log).

Ostrel is stateless; all shared state lives in a pluggable **Backend** (in-memory, Redis and Postgres).

## 1.2 Goals

- G1. Location-transparent RPC: callers address operations, not hosts.
- G2. Contracts first: every operation is declared in protobuf; every payload is validated.
- G3. Operation-level policy declared in the contract and enforced centrally.
- G4. Correct behaviour for long-running operations (30 minutes and more) across node restarts and redeploys.
- G5. Pluggable backends and pluggable edge transports without changing semantics.
- G6. Polyglot: first-class SDKs for Rust, Java, TypeScript (Node.js) and Python.
- G7. Single binary, Kubernetes-native, stateless, horizontally scalable.
- G8. Secure by default: deny-by-default authorization, short-lived tokens, no secrets in config maps.

## 1.3 Non-goals (v1)

- Topics / publish–subscribe (out of scope: Ostrel is an RPC system).
- NATS and Kafka backends (the design MUST allow adding them; they are not built in v1). Postgres is built in M12 ([§21a](21a-backend-postgres.md), [ADR 1300](../adr/1300-the-roadmap-continues-past-m11-with-m12-the-postgres-backend.md)).
- Exactly-once execution.
- Resuming broken streams; retries/dedup/re-attach for streams; broadcast of streams.
- Browser clients over gRPC (no gRPC-Web, no Connect protocol). Browser/external clients use the HTTP+SSE listener.
- Stream-request and channel exchange patterns over HTTP (would need a future WebSocket listener).
- mTLS client authentication.
- Per-tenant backends.
- Large-payload offload to object storage.
- Configuration changes from the UI (config is file-based, restart to apply).
- Helm chart.
- Same-node in-memory stream bypass optimization.
- Redis Cluster mode (a possible future separate backend kind, see [§21.1](21-backend-redis.md) and [ADR 0029](../adr/0029-redis-cluster-and-multi-region.md)).
- Multi-region / multi-cluster federation ([ADR 0029](../adr/0029-redis-cluster-and-multi-region.md)).
