# Ostrel — Technical Specification

**Version:** 1.0 (implementation baseline)
**Status:** Approved design, ready for implementation
**Audience:** engineers and LLM coding agents implementing Ostrel

---

## 0. How to read this document

### 0.1 Normative language

The key words **MUST**, **MUST NOT**, **REQUIRED**, **SHALL**, **SHOULD**, **SHOULD NOT**, **MAY** and **OPTIONAL** are used as described in RFC 2119 / RFC 8174.

### 0.2 Provenance markers

Every requirement in this spec either comes from an explicit product decision or is a default chosen by the spec author to make the design complete. The latter are marked:

- **[SD]** — *Spec Default.* Not explicitly decided by the product owner; chosen to make the spec implementable. Implement as written, but these are the first candidates for change. All [SD] items are also indexed in §33.

Unmarked requirements are product decisions and MUST NOT be changed without product-owner approval.

### 0.3 Instructions for implementing agents

1. Implement milestone by milestone (§31). Each milestone has acceptance criteria; do not start the next milestone until they pass.
2. The **Backend conformance suite** (§19.6) is the executable specification for backend behaviour. Write the tests for a backend method before implementing the method.
3. When this spec is silent or ambiguous, choose the option that (a) never weakens a delivery, safety or security guarantee stated here, (b) keeps the backend trait semantic and atomic, and (c) is the simplest. Record the choice in `docs/decisions/NNNN-title.md` (ADR format) in the repo.
4. Never interpret CEL, retry rules, or timeouts inside a backend adapter (§19.1 rule 2).
5. Names in this spec (crate names, proto packages, message names, config keys, metric names, HTTP paths, outcome codes) are normative. Do not rename them.

### 0.4 Document map

| § | Topic |
|---|---|
| 1 | Product overview, goals, non-goals |
| 2 | Glossary (ubiquitous language) |
| 3 | Architecture |
| 4 | Repository, crates, build |
| 5 | Binary & subcommands |
| 6 | Deployment & runtime |
| 7 | Configuration system |
| 8 | Contracts & IDL (`ostrel/options.proto`) |
| 9 | Registry |
| 10 | Op Policy (full field reference) |
| 11 | Call model & lifecycle |
| 12 | Outcomes |
| 13 | Retries & redelivery |
| 14 | Idempotency & dedup |
| 15 | Broadcast |
| 16 | Streaming |
| 17 | Cancellation, detach, attach |
| 18 | Responders: sessions, registrations, leases, capacity, progress |
| 19 | Backend abstraction & conformance |
| 20 | In-memory backend |
| 21 | Redis backend |
| 22 | Clustering, reapers, notifications, failure handling |
| 23 | Edge: gRPC gateway protocol |
| 24 | Edge: HTTP + SSE API |
| 25 | Authentication & authorization |
| 26 | Quotas & capacity |
| 27 | Payload handling & encryption at rest |
| 28 | Observability |
| 29 | Control plane (Admin API, UI, CLI, MCP) |
| 30 | SDKs & codegen |
| 31 | Milestones & acceptance criteria |
| 32 | Security considerations |
| 33 | Index of spec defaults and open items |
| A–F | Appendices: full proto files, example config, example contract, Redis key schema, state machines, conformance test catalogue |

---

## 1. Product overview

### 1.1 What Ostrel is

Ostrel is an RPC gateway written in Rust. Clients connect to Ostrel over durable connections and play one or both of two roles:

- **Callers** invoke *operations* by name (e.g. `acme.orders.v1.Orders/Create`). A caller never knows which process will serve its call.
- **Responders** register to serve operations, in a named *group*. Ostrel load-balances calls among the responders of a group, and can broadcast a call to one responder in every group.

Between callers and responders, Ostrel enforces:

- schema validation against protobuf contracts held in its built-in **Registry**;
- per-operation policy: timeouts (seconds to hours), delivery guarantees, retries, deduplication, quotas, stream flow control;
- authentication of workloads (Ostrel is an OAuth 2.0 authorization server for its clients) and of end users (Ostrel is a resource server for external OIDC issuers), and CEL-based authorization per operation;
- observability (OpenTelemetry traces, structured logs, Prometheus metrics, audit log).

Ostrel is stateless; all shared state lives in a pluggable **Backend** (v1: in-memory and Redis).

### 1.2 Goals

- G1. Location-transparent RPC: callers address operations, not hosts.
- G2. Contracts first: every operation is declared in protobuf; every payload is validated.
- G3. Operation-level policy declared in the contract and enforced centrally.
- G4. Correct behaviour for long-running operations (30 minutes and more) across node restarts and redeploys.
- G5. Pluggable backends and pluggable edge transports without changing semantics.
- G6. Polyglot: first-class SDKs for Rust, Java, TypeScript (Node.js) and Python.
- G7. Single binary, Kubernetes-native, stateless, horizontally scalable.
- G8. Secure by default: deny-by-default authorization, short-lived tokens, no secrets in config maps.

### 1.3 Non-goals (v1)

- Topics / publish–subscribe (out of scope: Ostrel is an RPC system).
- NATS, Postgres, Kafka backends (the design MUST allow adding them; they are not built in v1).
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
- Redis Cluster mode **[SD]** (see §21.1).
- Multi-region / multi-cluster federation **[SD]**.

---

## 2. Glossary (ubiquitous language)

These terms are normative. Code, docs, logs, metrics, UI and SDKs MUST use them. Avoid synonyms: do not say *provider, server, callee, worker* (say **Responder**); *scatter* (say **Broadcast**); *shape/mode* for exchange patterns (say **Exchange Pattern**); *broker/store* (say **Backend**).

### 2.1 Topology

| Term | Definition |
|---|---|
| **Ostrel** | The application (gateway). |
| **Node** | One Ostrel process (one k8s pod). Has a unique `node_id` generated at startup [SD: `n_` + UUIDv7]. |
| **Cluster** | All nodes sharing one Backend. |
| **Backend** | The pluggable adapter holding all shared state and moving invocations, results and stream items. One concept; adapters declare **Capabilities**. v1 adapters: `memory`, `redis`. |
| **Listener** | One edge transport endpoint (a bound port speaking one protocol). Kinds: `grpc`, `http`. |
| **Edge** | All data-plane listeners together. |
| **Registry** | Ostrel's built-in store and validator of contracts. |
| **Data plane** | Everything involved in calls: listeners, call processing, backend. |
| **Control plane** | Admin API, built-in UI, CLI (`ostrel ctl`) and MCP endpoint; served on the control port. |

### 2.2 Participants

| Term | Definition |
|---|---|
| **Client** | Any process connected to Ostrel through an SDK (or HTTP). Identified by `client_id`. |
| **Caller** | Role: a client invoking operations. |
| **Responder** | Role: a client serving operations. A process may be both caller and responder. |
| **Handler** | Responder code that executes one operation. |
| **Principal** | An authenticated identity (a client, an end user, or a control-plane user). |
| **Session** | A responder process's long-lived `Session` stream to one node (§18). |
| **Responder instance** | One Session; identified by `session_id`; carries instance labels. |

### 2.3 Contracts

| Term | Definition |
|---|---|
| **Contract** | One protobuf package with a major version suffix (e.g. `acme.orders.v1`), registered with its dependency closure. |
| **Revision** | One accepted version of a contract within its major version. Has a monotonically increasing number and a content hash. |
| **Service** | A protobuf `service` in a contract. |
| **Operation (op)** | One `rpc` in a service. Identified by **OpId** `<package>.<Service>/<Method>`. |
| **Exchange Pattern** | `REQUEST_RESPONSE` (unary), `REQUEST_STREAM` (server-stream), `STREAM_REQUEST` (client-stream), `CHANNEL` (bidi). Derived from the `stream` keywords. Prose form: request-response, request-stream, stream-request, channel. |
| **Op Policy** | The effective settings of an op, resolved from layers (§7.2). |
| **Declared error** | An application error message type listed in an op's `errors` option. |

### 2.4 Routing

| Term | Definition |
|---|---|
| **Group** | A named set of responder registrations for an op. Calls are load-balanced within a group. Different groups are independent. |
| **Registration** | A responder's declaration "this session serves ops {X, Y…} in group G with capacity C". Identified by `reg_id`. |
| **Lease** | Time-bounded liveness of a registration or an attempt, renewed by heartbeats. |
| **Heartbeat** | Periodic Session frame renewing leases and reporting in-flight attempts. |
| **Credits** | Number of additional invocations (or stream items) a receiver is willing to accept. |
| **Dispatch** | How a call is routed: **Unicast** (one responder in one group) or **Broadcast** (one responder in each group of a membership snapshot). |
| **Group selection** | For unicast: how the group is chosen: `ANY`, `PREFERRED`, `TARGETED`. |
| **Branch** | In a broadcast, the part of the call delivered to one group. |
| **Collect Policy** | How broadcast branch results determine call completion: `ALL`, `FIRST_OK`, `QUORUM(n)`. |
| **Membership snapshot** | The set of groups with ≥1 live registration for an op at dispatch time. |

### 2.5 Execution

| Term | Definition |
|---|---|
| **Call** | One logical request by a caller. Identified by `call_id` [SD: `c_` + UUIDv7]. Has a **Deadline**. |
| **Invocation** | One delivery of (a branch of) a call to one responder. |
| **Attempt** | A numbered invocation of a call/branch: `attempt = 1, 2, …`. Identified by **AttemptRef** `(call_id, branch, attempt)`; `branch` is the group name for broadcast and `""` for unicast. |
| **Retry** | A new attempt started by Ostrel because of the outcome of a previous attempt, per the op's retry policy. |
| **Redelivery** | A new attempt started because the previous attempt's lease expired (`AT_LEAST_ONCE` only). |
| **Current attempt** | The attempt of a call/branch whose number equals `current_attempt`, the number most recently assigned by first dispatch, a retry schedule or a redelivery (§11.7, §13.5). |
| **Stopping** | State of a running attempt that Ostrel has decided to end (deadline, cancel, attempt/progress timeout, collect satisfied): cancel sent; ends when the handler stops or its lease is lost, optionally bounded by `stop_grace` (§11.10–§11.11). |
| **Outcome** | How an attempt, a branch, or a call ended (§12). |
| **Executed** | Whether a handler ran: `NO`, `YES`, `UNKNOWN`. |
| **Deadline** | Absolute time by which a call must complete: `admitted_at + timeout`. |
| **Attach** | Joining an existing call (by `call_id`, or via the dedup record of an idempotency key). |
| **Re-attach** | Attaching again after a connection loss. |
| **Detach** | Stopping waiting for a call without affecting it. |
| **Cancel** | Requesting that a call stop, for every attached party. |
| **Attachment** | One party waiting on a call; has its own deadline. |
| **Idempotency Key** | Caller-provided (field or header) key identifying a logical request. |
| **Dedup Scope** | String identifying the owner namespace of idempotency keys (e.g. a tenant). |
| **Dedup Window** | How long a dedup record lives after admission. |
| **Dedup Record** | Backend record mapping `(op, scope, key)` to a call and request hash. |
| **Delivery mode** | `AT_MOST_ONCE` or `AT_LEAST_ONCE`. |

### 2.6 Security

| Term | Definition |
|---|---|
| **Client auth** | Workload authentication. Ostrel is the OAuth 2.0 authorization server (client credentials grant). |
| **User auth** | On-behalf-of end-user authentication. Ostrel is a resource server for external OIDC issuers. |
| **Control auth** | Authentication for the control plane. Ostrel is a resource server (and OIDC relying party for UI login). |
| **Attributes** | Normalized identity values extracted from tokens via CEL mappings (`user.subject`, `user.tenant`, …). |
| **Tenant** | String attribute resolved per call by a configurable CEL expression. `""` if none. |

---

## 3. Architecture

### 3.1 Component overview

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

### 3.2 Request flow — unicast request-response (happy path)

1. The caller SDK opens an `Invoke` stream on a gRPC listener, authenticated with its client access token, and sends a `CallHeader` frame with the op, payload and options.
2. The node authenticates the client token (§25.2) and, if present, the on-behalf-of user token (§25.3), resolves attributes and the tenant.
3. The node resolves the op in the Registry (latest revision of its contract), checks deprecation and visibility for this listener, decodes and validates the payload, evaluates `authz.call` (CEL).
4. The node snapshots the Op Policy, applies caller tightening (§10.3), computes the deadline.
5. The node calls `backend.admit()` — atomically: quota checks, dedup claim, call record creation (§19.3). Result: `Admitted`, `Attached`, `Conflict` or `Throttled`.
6. If admitted: the node checks membership, selects a group (§11.4), waits for a responder if configured, and calls `backend.dispatch()`.
7. The backend enqueues the invocation for the group and notifies nodes holding sessions registered for that op/group.
8. A node holding a responder session with free credits calls `backend.claim_invocations()`, receives the invocation (assigned to that registration, with an attempt lease), and pushes an `Invocation` frame over the Session.
9. The responder SDK runs the handler; heartbeats renew the attempt lease; optional progress.
10. The responder sends a `Result` frame (to whatever node it is connected to now). That node calls `backend.complete()` (first-wins), which records the outcome and result, releases quota slots, updates the dedup record, and notifies the nodes watching the call.
11. The caller's node receives the notification (or polls), reads the call record, and sends the `Final` frame to the caller.

### 3.3 State ownership

- **Nodes** own only: live client connections, in-memory caches (contracts, JWKS, DEKs), local timers, and the in-memory wait for responders of at-most-once calls (§11.5).
- **Backend** owns everything shared: contracts, node records, registrations, leases, call records, attempt assignments, dedup records, quota counters, queues, stream channels, wrapped DEKs, audit records.
- **Cluster config file** owns: defaults and caps, listeners, issuers, client registry, ownership, quotas, tenancy, key provider settings. It is read at startup only.

### 3.4 Key architectural rules

- R1. Calls are addressed by `call_id`, never by connection. Any node can serve any step of any call.
- R2. Nodes never talk to each other directly. All coordination goes through the backend (state + notifications).
- R3. Notifications are hints. Every waiting component also polls (§22.4) and MUST converge without notifications.
- R4. Time comparisons for expiry happen inside the backend using the backend's clock (§19.2).
- R5. The core owns policy; the backend owns state.
- R6. Every request is fully authenticated, authorized and validated before any backend write except rate-limit accounting.

---

## 4. Repository, crates, build

### 4.1 Layout

```
ostrel/
├── Cargo.toml                  # [workspace]
├── crates/
│   ├── ostrel/                 # the binary (clap subcommands, wiring)
│   ├── ostrel-core/            # call lifecycle, outcomes, policy resolution, retries, dedup logic,
│   │                           # broadcast/collect, streams, reapers, cancellation, attachments
│   ├── ostrel-backend/         # Backend trait, types, capabilities, conformance test suite (as a lib)
│   ├── ostrel-backend-memory/  # in-memory adapter (with injectable clock)
│   ├── ostrel-backend-redis/   # Redis adapter (Lua scripts, key schema)
│   ├── ostrel-registry/        # contract storage logic, descriptor pools, compat checker, option parsing
│   ├── ostrel-auth/            # authorization server, resource server, JWKS cache, CEL env, attributes
│   ├── ostrel-crypto/          # [SD] payload encryption, key providers (static, aws-kms)
│   ├── ostrel-edge-grpc/       # gRPC listener: Gateway service (Invoke, Attach, Cancel, GetCall, Session)
│   ├── ostrel-edge-http/       # HTTP+SSE listener, JSON transcoding
│   ├── ostrel-control/         # Admin API, UI (askama + htmx), MCP endpoint, control auth
│   ├── ostrel-proto/           # ostrel/options.proto, ostrel/gateway/v1/*.proto, generated Rust
│   ├── ostrel-codegen/         # protoc plugin implementation + per-language templates
│   ├── ostrel-sdk/             # Rust SDK runtime
│   └── ostrel-testkit/         # [SD] shared test utilities, fake clock, chaos helpers
├── sdks/
│   ├── java/                   # Gradle project: ostrel-sdk (runtime), ostrel-testkit
│   ├── ts/                     # npm workspace: @ostrel/sdk, @ostrel/testkit
│   └── python/                 # pyproject: ostrel (runtime + testkit)
├── proto/ostrel/               # canonical .proto sources (copied into ostrel-proto at build)
├── docs/decisions/             # ADRs written by implementers
└── tests/                      # cross-crate integration & end-to-end tests
```

`ostrel-crypto` and `ostrel-testkit` are [SD] additions to the accepted crate list; they MAY be folded into `ostrel-core` if preferred.

### 4.2 Toolchain and dependencies [SD]

- Rust stable, MSRV pinned in `rust-toolchain.toml` (latest stable at project start), edition 2021 or later.
- Async runtime: `tokio` (multi-threaded).
- Recommended crates (implementers MAY substitute equivalents; record in an ADR):

| Purpose | Crate |
|---|---|
| gRPC | `tonic`, `prost`, `prost-types` |
| Runtime descriptors | `prost-reflect` (with `serde` feature for JSON mapping) |
| HTTP | `axum`, `hyper`, `tower`, `tower-http` |
| Redis | `fred` or `redis` (async, RESP3, TLS, Sentinel) |
| CEL | `cel-interpreter` (see §25.6.4 for type-checking caveat) |
| JWT/JOSE | `jsonwebtoken` or `josekit` |
| Password hashing | `argon2` |
| AEAD | `aes-gcm` |
| AWS KMS | `aws-sdk-kms`, `aws-config` |
| Templates | `askama` (+ htmx served as an embedded static asset) |
| Static assets embedding | `rust-embed` or `include_dir` |
| MCP | `rmcp` (official Rust MCP SDK) |
| Telemetry | `tracing`, `tracing-subscriber` (JSON), `opentelemetry`, `opentelemetry-otlp`, `tracing-opentelemetry`, `prometheus-client` |
| CLI | `clap` (derive) |
| Config | `serde`, `serde_yaml` (or `serde_yml`), `humantime-serde` |
| IDs | `uuid` (v7) |

### 4.3 Build outputs

- One statically linkable binary `ostrel` (Linux x86_64 and aarch64 musl targets [SD]); container image `ostrel:<version>` based on `gcr.io/distroless/static` [SD].
- The UI's static assets (htmx, CSS, icons) MUST be embedded in the binary.
- Each SDK is published from `sdks/*` with the same version number as the binary (§30.9).

---

## 5. Binary & subcommands

The single binary `ostrel` exposes these subcommands (clap). Global flags: `--config <path>` (default `/etc/ostrel/ostrel.yaml`), `--log-format json|text` (default json), `--log-level`.

| Subcommand | Purpose |
|---|---|
| `ostrel serve` | Run a node (data listeners, control port, ops port, reapers). |
| `ostrel migrate` | Initialize/upgrade the backend's layout; idempotent; run as a k8s Job before rollout. Exits 0 on success. |
| `ostrel dev` | Single-process development mode: in-memory backend, permissive auth (§5.2), all listeners on localhost defaults, UI enabled without login. |
| `ostrel config check` | Load and fully validate the config file (incl. CEL compilation, key material presence via env, issuer URLs syntactically valid). Exits non-zero with a list of errors. Does not contact the backend unless `--with-backend`. |
| `ostrel ctl <…>` | Control-plane CLI (§29.4). |
| `ostrel contract check <files…>` | Dry-run contract validation against a cluster (calls Admin API `:check`), or `--offline` for local-only checks (no breaking-change check). |
| `ostrel contract push <files…>` | Push a contract (calls Admin API). Flags: `--force` (admin only, breaking rollback). |
| `ostrel keygen` | Generate a signing key (JWK, Ed25519 default) or a static payload encryption key; prints JSON to stdout. Flags: `--kind signing|payload`, `--alg EdDSA|ES256`. |
| `ostrel secret hash` | Read a client secret from stdin, print its argon2id PHC string. |
| `ostrel version` | Print binary version, gateway protocol versions, supported SDK window. |

### 5.1 Busybox-style codegen

If `argv[0]`'s file name is `protoc-gen-ostrel` (e.g. via symlink), the binary MUST act as a protoc/buf plugin: read a `CodeGeneratorRequest` from stdin, write a `CodeGeneratorResponse` to stdout (§30.8). No other output on stdout.

### 5.2 `ostrel dev` permissive auth

In dev mode:
- Client auth: any client may obtain a token with `client_id` = any string and no credentials at the token endpoint; SDKs MAY also connect with no token (identity `dev`).
- User auth: on-behalf-of tokens are parsed without signature verification and their claims used as-is (attribute mappings still apply if configured); a startup banner warns loudly.
- Authz rules evaluate normally, but the default rule when none is defined is `true` (allow).
- Control plane: no login, all roles.
- The in-memory backend is used regardless of config.

### 5.3 `serve` with the in-memory backend

`serve` MAY run with `backend.kind: memory`. It MUST log a WARN at startup and every 10 minutes [SD] stating that only a single replica is supported. It MUST also record its `node_id` in the in-memory node table; there is no way to detect other replicas, so correctness with >1 replica is undefined.

---

## 6. Deployment & runtime

### 6.1 Kubernetes objects

Ostrel v1 consists of exactly these Kubernetes objects (no Helm chart is shipped; example manifests live in `deploy/examples/` [SD]):

| Object | Command | Notes |
|---|---|---|
| **Deployment** (+ HorizontalPodAutoscaler) | `ostrel serve` | Stateless nodes. All listeners, the control port and the ops port run in the same pod. |
| **Job** (run before each rollout) | `ostrel migrate` | Idempotent backend layout init/upgrade. |
| **ConfigMap** | — | Mounted at `/etc/ostrel/ostrel.yaml`. |
| **Secret(s)** | — | Mounted as env vars or files: signing keys, payload keys, Redis URL/password, control cookie key, UI OIDC client secret, client secrets (if env refs used). |
| **Service(s)** | — | One per exposure: internal data (gRPC), public data (HTTP; fronted by ingress), control (internal only), ops (cluster-internal, scraped by Prometheus). |

There are **no** StatefulSets, DaemonSets or CronJobs. Housekeeping runs inside every node (§22).

`ostrel config check` SHOULD run in CI before the ConfigMap is applied, and MAY additionally run as an initContainer.

Redis is not deployed by Ostrel.

### 6.2 Ports [SD]

| Port | Purpose | Auth |
|---|---|---|
| 7700 | default internal gRPC listener (also serves `/oauth2/token`, `/.well-known/*`) | Client auth |
| 7710 | default public HTTP+SSE listener | per listener config |
| 7790 | control port: Admin API, UI, MCP | Control auth |
| 9090 | ops port: `/livez`, `/readyz`, `/metrics` | none (cluster-internal) |

Listener ports are fully configurable (§7.4); these are defaults used by `ostrel dev` and examples.

### 6.3 Probes

- `GET /livez` → 200 while the process event loop is responsive. Never depends on the backend.
- `GET /readyz` → 200 only when ALL hold: backend reachable (a `now()` call succeeded within the last 5 s [SD]); contracts loaded at least once; signing keys loaded; config valid; node not draining. Otherwise 503 with a JSON body listing failing checks.
- `GET /metrics` → Prometheus/OpenMetrics text.

### 6.4 Startup sequence

1. Parse CLI, load config file, validate (same code as `config check`). Abort on error.
2. Load secrets from env/files (signing keys, payload keys, cookie key). Abort if required ones are missing.
3. Initialize telemetry.
4. Connect backend; verify layout version (written by `migrate`); abort if the layout is older than required (message: "run ostrel migrate") or newer than supported.
5. Register node (`node_heartbeat`), start node heartbeat loop.
6. Load all contracts (`contracts(since: 0)`), build descriptor pools, re-validate every op's policy against the current config (§9.9).
7. Fetch JWKS of configured issuers (failures are logged; retried in background; they do not block readiness, but tokens from that issuer fail until fetched).
8. Start reapers, sweepers, notification subscriptions.
9. Start ops port, control port, data listeners.
10. Mark ready.

### 6.5 Graceful shutdown (drain)

On SIGTERM (or SIGINT):

1. Mark not-ready (`/readyz` → 503) immediately.
2. Stop accepting new connections on data listeners.
3. On every open gRPC connection send HTTP/2 GOAWAY; on every `Session` send a `GoAway{reason: DRAINING}` frame; on every open `Invoke`/`Attach` stream of a **request-response** call send a `Moved` frame [SD] telling the SDK to re-attach elsewhere, then close the stream; on SSE streams send an `event: reconnect` event with the call id, then close.
4. Streaming calls (`REQUEST_STREAM`, `STREAM_REQUEST`, `CHANNEL`) on this node are terminated with `STREAM_INTERRUPTED` after `node.stream_drain_grace` [SD default 5 s] so that in-flight items can flush.
5. Wait until all client connections are closed or `node.drain_timeout` [SD default 30 s] elapses.
6. Stop reapers, deregister node (best-effort), exit 0.

`terminationGracePeriodSeconds` MUST be ≥ `drain_timeout` + 5 s. In-flight unary calls are not affected by node shutdown: their state is in the backend, responders reconnect and deliver results to another node, and callers re-attach (§17.4).

### 6.6 Linkerd and network notes

- Linkerd balances HTTP/2 **per request (stream)**; each `Invoke` is its own stream and is balanced independently. A `Session` is pinned to one node for its lifetime; that is correct because invocations reach it through the backend.
- Linkerd and any ingress/load balancer MUST NOT impose request timeouts shorter than the largest op timeout (`caps.max_timeout`), and idle timeouts MUST exceed the keepalive intervals. Document in deploy examples: Linkerd `timeout` policies unset (or ≥ `caps.max_timeout`) for Ostrel routes.
- Keepalives: gRPC listeners send HTTP/2 PING every `keepalive.interval` [SD 20 s] and close if not acknowledged within `keepalive.timeout` [SD 10 s]; SSE sends a comment line `: ka` every `listeners[].http.sse_keepalive_interval` [SD 15 s]; SDKs send HTTP/2 PINGs at the same rate.
- HTTP/2 PINGs are hop-by-hop: behind Linkerd they only reach the local proxy and cannot detect a dead node end-to-end. Therefore Ostrel also sends an **application-level `Keepalive` frame** on every open `Invoke`/`Attach` stream every `housekeeping.invoke_keepalive_interval` [SD 30 s]. If an SDK misses 3 consecutive keepalives it treats the stream as broken: request-response calls re-attach (§17.4), streams report `STREAM_INTERRUPTED`. Session liveness is covered by `HeartbeatAck`s (an SDK that gets no `HeartbeatAck` for 3 heartbeat intervals reconnects and resumes).

---

## 7. Configuration system

### 7.1 Sources

1. **Built-in defaults** (compiled into the binary).
2. **Cluster config file** (YAML; mounted from a ConfigMap). Read **once at startup**; every change requires a (rolling) restart.
3. **Secrets** referenced from the config file via `*_env` (environment variable name) or `*_file` (file path) keys. For every secret field `foo`, the config accepts exactly one of `foo_env` or `foo_file`. Raw secrets MUST NOT appear in the file; `config check` rejects keys that look like inline secrets where a reference is expected.
4. **Contracts** (IDL options) in the Registry — live, no restart.
5. **Call-time options** from callers — may only tighten (§10.3).
6. **Responder settings** at registration — may only narrow (§18.4).

### 7.2 Op Policy resolution

For each op the **effective Op Policy** is computed as:

```
built-in defaults
  ⊕ config.defaults.op_policy
  ⊕ (ostrel.service_defaults) on the service      [SD layer]
  ⊕ (ostrel.op) on the rpc
  ⊕ config.groups.overrides (only group_max_in_flight per group)
  → validate against config.caps  (reject at registration; mark INVALID at startup re-validation)
  → snapshot into the call record at admission
  ⊕ caller tightening (per call; clamps only)
```

Merge rules (`⊕`):
- Scalar fields: the higher layer wins if the field is **present** (proto3 `optional` presence or non-`UNSPECIFIED` enum).
- Message fields: merged field-by-field recursively.
- Repeated fields (e.g. `retry.retry_on`, `expose`, `errors`, `group_selection.preferred`): the higher layer **replaces** the whole list if non-empty.
- Every resolved field records its **source layer** (`builtin`, `cluster`, `service`, `op`, `group_override`, `caller`) for display in the UI and Admin API (§29).

### 7.3 Caps

`config.caps` sets hard upper bounds. An op whose resolved value exceeds a cap is **rejected at contract push/check** (never silently clamped). If a cap is lowered in config after contracts were registered, at startup the node marks the affected ops **INVALID**: calls to them are `REJECTED` with reason `POLICY_INVALID`, the condition is logged at ERROR, shown in the UI, and exported as metric `ostrel_registry_invalid_ops` (gauge). Readiness is not affected. [SD]

`config check` also fails if `defaults.op_policy` itself exceeds a cap.

### 7.4 Config file reference

All durations are humantime strings (`"30s"`, `"15m"`, `"4h"`), all sizes are strings with IEC units (`"1MiB"`) or integers (bytes). Unknown keys are an error. The full annotated example is Appendix B; the schema:

```yaml
cluster:
  name: string                       # REQUIRED; appears in tokens (aud default), metrics, UI

node:
  drain_timeout: duration            # [SD] 30s
  stream_drain_grace: duration       # [SD] 5s

backend:
  kind: memory | redis               # REQUIRED
  redis:
    url_env | url_file: string       # redis[s]://user:pass@host:port/db  (secret)
    mode: standalone | sentinel      # [SD] standalone
    sentinel: { master_name: string, nodes: [host:port], password_env|password_file }
    tls: { enabled: bool, ca_file: path, insecure_skip_verify: false }
    key_prefix: string               # [SD] "ostrel:"
    pool_size: int                   # [SD] 16 command connections per node
    pubsub_connections: int          # [SD] 1
    command_timeout: duration        # [SD] 2s ; node retry budget for backend calls = 3 tries within 3 × command_timeout, capped by the call deadline (§19.5)

listeners:                           # REQUIRED, ≥1 data listener
  - name: string                     # unique
    kind: grpc | http
    bind: "host:port"
    tls: { cert_file: path, key_file: path }   # optional; omit when mesh/ingress terminates TLS
    expose: [label]                  # visibility labels this listener serves; [SD] default ["internal"]
    require_client_auth: bool        # [SD] true
    accept_user_auth: bool           # [SD] true
    serve_oauth: bool                # serve /oauth2/token + /.well-known/* on this port; [SD] true for grpc kind
    max_connections: int             # [SD] 10000
    max_concurrent_streams_per_connection: int   # [SD] 1000 (grpc)
    keepalive: { interval: duration, timeout: duration }
    http:                            # kind: http only
      sse_keepalive_interval: duration           # [SD] 15s
      max_sync_wait: duration        # [SD] 60s; longer sync requests are auto-converted to async (§24.3)
      max_body_bytes: size           # [SD] = caps.max_request_bytes
      trusted_proxies: [cidr]        # for X-Forwarded-For in audit/logs
      cors:                          # [SD] optional; absent = CORS disabled (§24.9)
        allowed_origins: [string]
        max_age: duration

control:
  bind: "host:port"                  # [SD] 0.0.0.0:7790
  public_url: url                    # REQUIRED if ui.enabled (OIDC redirect base)
  ui: { enabled: bool }              # [SD] true
  mcp: { enabled: bool, allow_writes: bool }   # [SD] true, false
  session: { cookie_key_env|cookie_key_file, ttl: duration }   # [SD] ttl 8h

ops:
  bind: "host:port"                  # [SD] 0.0.0.0:9090

responders:
  lease_ttl: duration                # [SD] 30s
  heartbeat_interval: duration       # [SD] 10s ; MUST be ≤ lease_ttl/3 (config check)
  max_registrations_per_session: int # [SD] 64

defaults:
  op_policy: OpPolicy                # same fields as (ostrel.op), YAML form (§10)

caps:
  max_timeout: duration              # [SD] 4h
  max_attempt_timeout: duration      # [SD] = max_timeout
  max_wait_for_responder: duration   # [SD] 1h
  max_retry_attempts: int            # [SD] 10
  max_redeliveries: int              # [SD] 10
  max_request_bytes: size            # [SD] 16MiB
  max_response_bytes: size           # [SD] 16MiB
  max_cached_result_bytes: size      # [SD] 4MiB
  max_dedup_window: duration         # [SD] 7d
  max_result_retention: duration     # [SD] 24h
  max_stream_window_items: int       # [SD] 4096
  max_stream_window_bytes: size      # [SD] 64MiB
  max_item_bytes: size               # [SD] 16MiB
  max_idle_timeout: duration         # [SD] 24h
  max_capacity_per_session: int      # [SD] 1024
  max_group_max_in_flight: int       # [SD] 100000

groups:
  overrides:                         # per-group values that are deployment facts
    - ops: [op-glob]                 # e.g. "acme.orders.v1.*" ; glob over OpId
      group: string
      group_max_in_flight: int

tenancy:
  tenant: cel-string-expr            # [SD] see §25.5

metadata:                            # custom caller→responder metadata
  allowed_prefixes: [string]         # [SD] ["x-ostrel-meta-"] ; lowercase; applies to gRPC metadata keys and HTTP header names
  max_entries: int                   # [SD] 32
  max_total_bytes: size              # [SD] 8KiB

auth:
  client: ClientAuthConfig           # §25.2.3 (issuer, token_endpoint?, audience, token_ttl, signing_keys_env|file,
                                     #          federation[] {name, issuer, jwks_uri?, jwks_ca_file?, jwks_bearer_token_file?,
                                     #          audience, condition?, client_id, clock_skew?}, clients[], clients_files[])
  user: UserAuthConfig               # §25.3
  control: ControlAuthConfig         # §25.4
  authz:
    default_call: cel-bool-expr      # [SD] "false"  (deny when an op defines no rule)
    default_serve: cel-bool-expr     # [SD] "false"
    default_cancel: cel-bool-expr    # [SD] '(caller.client.id != "" && caller.client.id == call.client_id) || (caller.scope != "" && caller.scope == call.scope)'
  cel:
    max_expression_length: int       # [SD] 4096
    max_cost: int                    # [SD] 100000 evaluation cost units
    eval_timeout: duration           # [SD] 10ms

registry:
  retained_revisions: int            # [SD] 20
  ownership:
    - prefix: string                 # package prefix, e.g. "acme.orders."
      allow: cel-bool-expr           # over `control` identity, e.g. "'team-orders' in control.groups"

quotas: [QuotaConfig]                # §26.1

crypto:
  payload_encryption:                # §27
    provider: none | static | aws-kms          # default none
    static: { keys_env | keys_file }
    aws_kms:
      key_id: string                 # ARN or alias
      region: string
      dek_scope: cluster | tenant | tenant_op  # [SD] tenant_op
      tenant_keys: { <tenant>: key_id }        # requires dek_scope tenant|tenant_op (config check)
    dek_rotation: { max_age: duration, max_uses: int }     # [SD] 1h, 16777216
    dek_cache: { max_entries: int, ttl: duration }         # [SD] 10000, 5m

observability:
  otlp: { endpoint: url, protocol: grpc | http, headers_env|headers_file, sample_ratio: float }  # [SD] ratio 1.0 parent-based
  metrics: { exemplars: bool, group_label: bool }          # defaults false, true
  logs: { include_tenant: bool }     # [SD] true
  trace_user_attributes: [name]      # attributes copied to spans (opt-in, PII); default []
  log_user_attributes: [name]        # same for logs; default []

audit:
  store_in_backend: bool             # [SD] true
  retention: duration                # [SD] 7d

housekeeping:
  reaper_interval: duration          # [SD] 1s
  reaper_batch: int                  # [SD] 100
  sweep_interval: duration           # [SD] 30s (backends with native_expiry MAY run less often, §22.3)
  sweep_batch: int                   # [SD] 1000
  poll_interval: duration            # [SD] 1s  fallback polling for calls/queues (§22.4)
  contracts_poll_interval: duration  # [SD] 10s
  dispatch_grace: duration           # [SD] 5s  watchdog: an ADMITTED call not dispatched by then is dispatched by a reaper (§11.5)
  wait_recheck_interval: duration    # [SD] 2s  backend-driven waits re-check membership this often (§11.5)
  stop_grace: duration               # [SD] default unset (strict L32/L33); optional bound on stopping attempts (§11.11)
  claim_grace: duration              # [SD] 5s  minimum queue expiry (§11.5)
  invoke_keepalive_interval: duration   # [SD] 30s application keepalive on Invoke/Attach (§6.6)

sdk:
  supported_minor_window: int        # 4  (L119)
```

`config check` validates: schema, uniqueness of listener names and binds, all CEL expressions compile and type-check against their environments, all `*_env`/`*_file` references resolve (unless `--no-secrets`), `heartbeat_interval ≤ lease_ttl / 3`, defaults within caps, every `expose` label of `defaults.op_policy` is served by some listener, glob syntax, quota definitions, crypto settings consistent.

---

## 8. Contracts & IDL

### 8.1 Language

Contracts are plain protobuf (`proto3`; `edition 2023` files SHOULD also be accepted if the chosen compiler supports them [SD]). Services are declared with standard `service`/`rpc`/`stream` syntax. Ostrel semantics are declared with custom options from `ostrel/options.proto` (§8.3, Appendix A.1). gRPC is **not** involved in contract code generation: `protoc-gen-ostrel` generates Ostrel stubs (§30.8); messages are generated by each language's standard protobuf generator.

### 8.2 Packages, versions, identities

- Every contract package MUST end with a major version segment matching `v[1-9][0-9]*` optionally followed by `(alpha|beta)[1-9][0-9]*` [SD], e.g. `acme.orders.v1`, `acme.orders.v2beta1`.
- **OpId** = `<package>.<Service>/<Method>`, e.g. `acme.orders.v1.Orders/Create`. OpIds are case-sensitive.
- A breaking change requires a new package (`v2`). `v1` and `v2` are unrelated contracts: different ops, served side by side, separately registered by responders.
- **Exchange pattern** is derived: no `stream` → `REQUEST_RESPONSE`; `returns (stream X)` → `REQUEST_STREAM`; `(stream X) returns (Y)` → `STREAM_REQUEST`; both → `CHANNEL`.
- **Deprecation** uses the standard protobuf `deprecated` options: `option deprecated = true;` on an `rpc` (or on a `service`, applying to all its rpcs).

### 8.3 `ostrel/options.proto` (normative; complete file in Appendix A.1)

Extension field numbers **[SD]**: `50100`–`50101` (in the 50000–99999 range reserved for internal use). Before any public 1.0 release, a number MUST be requested from the protobuf global extension registry. Changing the number keeps `.proto` **source** unchanged (option names stay the same) but changes the **binary** descriptors: stored registry revisions, SDK-embedded descriptor sets and their content hashes encode options under the old number, which become unknown fields under the new `options.proto`. The migration therefore requires a dual-number transition period (Ostrel reads both numbers), re-encoding of stored revisions by `ostrel migrate`, and acceptance of both old and new content hashes for responder compatibility. An ADR must plan it.

```proto
syntax = "proto3";
package ostrel;
import "google/protobuf/descriptor.proto";

extend google.protobuf.MethodOptions  { OpOptions op = 50100; }
extend google.protobuf.ServiceOptions { OpOptions service_defaults = 50101; }
```

`OpOptions` fields (all optional; absence = inherit):

| Field | Type | Meaning |
|---|---|---|
| `dispatch` | enum `Dispatch {DISPATCH_UNSPECIFIED, UNICAST, BROADCAST}` | §11.3 |
| `delivery` | enum `Delivery {DELIVERY_UNSPECIFIED, AT_MOST_ONCE, AT_LEAST_ONCE}` | §11.6 |
| `timeout` | string duration | overall call timeout (deadline = admission + timeout) |
| `attempt_timeout` | string duration | per-attempt timeout (optional) |
| `wait_for_responder` | string duration | max wait for a live responder / free capacity |
| `idempotency` | `Idempotency` | §14 |
| `retry` | `Retry` | §13 |
| `max_redeliveries` | uint32 | §13.6 |
| `errors` | repeated string | declared application error message types (§12.4) |
| `authz` | `Authz {call, serve, cancel}` (CEL strings) | §25.7 |
| `expose` | repeated string | visibility labels (§24.8) |
| `group_selection` | `GroupSelection` | §11.4 |
| `collect` | `Collect` | §15.4 |
| `stream` | `StreamOptions` | §16 |
| `progress_interval` | string duration | §18.7 |
| `quotas` | repeated `Quota` | op-specific caller quotas (§26.1) |
| `max_request_bytes` | uint64 | §27.4 |
| `max_response_bytes` | uint64 | §27.4 |
| `group_max_in_flight` | uint32 | §26.4 |
| `result_retention` | string duration | how long a completed call stays attachable [SD] |
| `encrypt_payloads` | bool | §27 |
| `inspectable` | bool | §29.2 |
| `log_payloads` | bool | §28.2 |
| `json_unknown_fields` | enum `{JSON_UNKNOWN_FIELDS_UNSPECIFIED, REJECT, IGNORE}` | §24.6 |
| `forward_token` | bool | §25.8 |

Sub-messages:

```proto
message Idempotency {
  oneof source {
    string key_field  = 1;   // dotted path to a scalar request field, e.g. "order_id" or "meta.request_id"
    bool   key_header = 2;   // key supplied by caller out-of-band (gRPC header field / HTTP Idempotency-Key)
  }
  optional string window = 3;                    // dedup window, e.g. "24h"
  optional string scope  = 4;                    // CEL string expression; §14.3
  optional uint64 max_cached_result_bytes = 5;
}

message Retry {
  optional uint32  max_attempts = 1;             // total attempts incl. the first; 1 = no retries
  Backoff          backoff      = 2;
  repeated RetryOn retry_on     = 3;
  optional bool    prefer_different_responder = 4;
}
message Backoff {
  optional string initial    = 1;                // "200ms"
  optional double multiplier = 2;                // 2.0
  optional string max        = 3;                // "10s"
  Jitter          jitter     = 4;                // JITTER_UNSPECIFIED, NONE, FULL, EQUAL
}
enum RetryOn {
  RETRY_ON_UNSPECIFIED = 0;
  NO_RESPONDERS = 1; THROTTLED = 2; OVERLOADED = 3; APP_ERROR_RETRYABLE = 4;
  UNAVAILABLE = 5;                               // [SD] §12
  RESPONDER_LOST = 6; RESPONDER_FAILED = 7;      // AT_LEAST_ONCE only
  ATTEMPT_TIMEOUT = 8;                           // [SD] AT_LEAST_ONCE only
}

message Authz { optional string call = 1; optional string serve = 2; optional string cancel = 3; }

message GroupSelection {
  Mode mode = 1;                                 // MODE_UNSPECIFIED, ANY, PREFERRED, TARGETED
  repeated string preferred = 2;                 // PREFERRED: ordered group names
  optional string target = 3;                    // TARGETED: CEL string expr computing the group (optional)
}

message Collect {
  Policy policy = 1;                             // POLICY_UNSPECIFIED, ALL, FIRST_OK, QUORUM
  optional uint32 quorum = 2;                    // required for QUORUM
}

message StreamOptions {
  optional uint32 window_items   = 1;
  optional uint64 window_bytes   = 2;
  optional uint64 max_item_bytes = 3;
  optional uint64 max_items      = 4;
  optional string idle_timeout   = 5;
  optional bool   validate_items = 6;
}

message Quota {
  string name = 1;                               // unique within the op
  Kind kind = 2;                                 // KIND_UNSPECIFIED, RATE, CONCURRENCY
  string key = 3;                                // CEL string expr, e.g. "tenant"
  optional double rate_per_second = 4;           // RATE
  optional uint32 burst = 5;                     // RATE
  optional uint32 max_in_flight = 6;             // CONCURRENCY
  Mode mode = 7;                                 // MODE_UNSPECIFIED, EXACT, LOCAL
}
```

### 8.4 Example contract

```proto
syntax = "proto3";
package acme.orders.v1;

import "ostrel/options.proto";
import "acme/common/v1/money.proto";

service Orders {
  option (ostrel.service_defaults) = {
    timeout: "30s"
    authz: { serve: "client.labels.team == 'orders'" }
  };

  rpc Create(CreateOrderRequest) returns (CreateOrderResponse) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE
      idempotency: { key_field: "order_id" window: "24h" scope: "tenant" }
      retry: {
        max_attempts: 3
        retry_on: [NO_RESPONDERS, OVERLOADED, APP_ERROR_RETRYABLE, RESPONDER_LOST]
      }
      errors: ["OrderAlreadyExists", "InsufficientStock"]
      authz: { call: "'orders.write' in user.scopes && user.tenant == request.tenant_id" }
      expose: ["internal", "public"]
    };
  }

  rpc Export(ExportRequest) returns (ExportResponse) {
    option (ostrel.op) = { timeout: "45m" progress_interval: "60s" expose: ["public"] };
  }

  rpc Watch(WatchRequest) returns (stream OrderEvent) {
    option (ostrel.op) = {
      timeout: "4h"
      stream: { window_items: 128 idle_timeout: "10m" }
    };
  }

  rpc QuoteAll(QuoteRequest) returns (QuoteResponse) {
    option (ostrel.op) = {
      dispatch: BROADCAST
      collect: { policy: QUORUM quorum: 2 }
      timeout: "5s"
    };
  }
}

message CreateOrderRequest { string order_id = 1; string tenant_id = 2; repeated Item items = 3; }
message CreateOrderResponse { string order_id = 1; acme.common.v1.Money total = 2; }
message OrderAlreadyExists { string order_id = 1; }
message InsufficientStock { string sku = 1; int32 available = 2; }
// … remaining messages omitted
```

Declared error names in `errors` are resolved first relative to the op's package, then as fully-qualified names.

---

## 9. Registry

### 9.1 Unit of registration

A **contract** is one protobuf package (`acme.orders.v1`). A push carries a `FileDescriptorSet` containing every file of that package **and its full transitive dependency closure** (e.g. `acme/common/v1/money.proto`, `ostrel/options.proto`, `google/protobuf/*.proto`). Each revision is materialized at runtime as **its own `prost_reflect::DescriptorPool`**, so two contracts may embed different versions of a shared package without conflict. There is no global type namespace.

Only files belonging to the pushed package may contain services that become ops. Services in dependency files are ignored (they belong to their own contracts).

### 9.2 Canonical form and content hash

Before hashing or storing, the descriptor set is canonicalized:
1. remove `source_code_info` from every file;
2. ensure every field has `json_name` populated (compute the default lowerCamel name when absent);
3. sort files by name; keep messages/fields in declaration order;
4. serialize with deterministic protobuf encoding.

`content_hash = "sha256:" + hex(SHA-256(canonical bytes))`. SDK codegen MUST embed the canonical descriptor set (and hash) of the contract it was generated from (§30.8), using the same algorithm, so hashes compare equal.

### 9.3 Revisions

- Revision numbers are per contract, starting at 1, incremented by 1 on every accepted push whose content hash differs from the latest. Pushing identical content is a no-op returning the existing revision.
- The backend also maintains a **global change sequence** (`Rev` in the backend API) incremented on every revision write, deprecation change or deletion, so nodes can fetch "everything since seq N".
- Retention: the latest `registry.retained_revisions` revisions per contract are kept (for diff/rollback/UI); older ones are deleted by the sweeper, but never before `caps.max_timeout + max(caps.max_result_retention, caps.max_dedup_window) + 1 d` has passed since they stopped being the latest. If a call nevertheless references a revision that is gone (e.g. a call that outlived its deadline without `stop_grace`), nodes validate/transcode with the **latest revision of the same contract**, which is compatible within the major version (§9.7) [SD]. The latest revision is never deleted except by contract deletion.

### 9.4 Storage and distribution

- Revisions are stored in the backend (`put_revision`, §19.3) with: package, revision, content_hash, canonical descriptor bytes, pushed_by (control principal), pushed_at, force flag, change summary.
- Each node holds all latest revisions (and pools) in memory. Nodes learn about changes by subscribing to the `contracts` notification channel and by polling `contracts(since: last_seq)` every `housekeeping.contracts_poll_interval`.
- A newly pushed revision takes effect on each node as soon as that node loads it (eventual consistency, typically < 1 s with notifications, ≤ poll interval otherwise). Calls already admitted keep the revision and policy they snapshotted.

### 9.5 Push and check flow

`POST /api/v1/contracts:check` and `POST /api/v1/contracts:push` (§29.1) accept `{ package, descriptor_set (base64 or binary multipart), force?: bool }`. `ostrel contract check|push` builds the descriptor set from `.proto` files using a pure-Rust compiler (`protox` [SD]) with include paths (`-I`) or accepts a prebuilt `--descriptor-set file.binpb` (e.g. from `buf build -o`).

Both endpoints run the **same validation pipeline**; `check` stops before writing:

1. **Parse & link**: the set decodes, all imports are present, a descriptor pool builds. The requested package exists in the set.
2. **Ownership**: the control principal satisfies the `allow` CEL of the longest matching `registry.ownership` prefix (no matching prefix ⇒ only `admin` may push) [SD].
3. **Naming**: package version segment (§8.2); group names in options match `^[a-z0-9][a-z0-9._-]{0,62}$` [SD]; quota names unique per op.
4. **Options**: every `(ostrel.op)` / `(ostrel.service_defaults)` parses; no unknown fields inside them.
5. **Effective policy** resolution (§7.2) with the current cluster config, then the **semantic rules** (§9.6).
6. **CEL**: every expression compiles and type-checks in its environment (§25.6), including request-field references against the request message type.
7. **Caps** (§7.3).
8. **Servability** (§24.8): for every op and every label in its effective `expose`, at least one listener serving that label supports the op's exchange pattern and dispatch.
9. **Breaking-change check** (§9.7) against the latest revision, unless this is the first revision. A failure can be overridden only by `force: true` with role `admin`; forced pushes are audited.
10. **Write** (push only): `put_revision` with optimistic concurrency (`expect_prev` = latest seq seen); on conflict, re-run from step 9 once, then fail with `409`.

Response: `{ ok, revision?, content_hash, errors: [{path, code, message}], warnings: [...] , diff_summary }`. Error paths use descriptor element names, e.g. `acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on`. The CLI maps them back to file/line using the source info it compiled locally.

### 9.6 Semantic validation rules

Each rule has a stable code (used in error responses):

| Code | Rule |
|---|---|
| `ALO_REQUIRES_UNARY` | `delivery: AT_LEAST_ONCE` ⇒ exchange pattern `REQUEST_RESPONSE`. |
| `ALO_REQUIRES_IDEMPOTENCY` | `AT_LEAST_ONCE` ⇒ `idempotency.source` set. |
| `IDEMPOTENCY_REQUIRES_UNARY` | `idempotency` set ⇒ `REQUEST_RESPONSE`. |
| `IDEMPOTENCY_FIELD` | `key_field` path resolves through singular message fields to a singular scalar field of type `string`, `bytes`, or any integer type; not `repeated`, not a map. |
| `DEDUP_WINDOW_LT_TIMEOUT` | `idempotency.window ≥ timeout`. |
| `BROADCAST_REQUIRES_UNARY` | `dispatch: BROADCAST` ⇒ `REQUEST_RESPONSE`. |
| `GROUP_SELECTION_UNICAST_ONLY` | `group_selection` set (non-default) ⇒ `UNICAST`. |
| `PREFERRED_NEEDS_GROUPS` | `PREFERRED` ⇒ `preferred` non-empty. |
| `TARGET_ONLY_TARGETED` | `group_selection.target` ⇒ `mode: TARGETED`. |
| `COLLECT_BROADCAST_ONLY` | non-`ALL` collect policy ⇒ `BROADCAST`. |
| `QUORUM_VALUE` | `QUORUM` ⇒ `quorum ≥ 1`. (At runtime, quorum > snapshot size ⇒ `INCOMPLETE` once all branches finish.) |
| `RETRY_SAFETY` | `AT_MOST_ONCE` ⇒ `retry_on ⊆ {NO_RESPONDERS, THROTTLED, OVERLOADED, APP_ERROR_RETRYABLE, UNAVAILABLE}`. |
| `RETRY_STREAMS` | streaming exchange patterns ⇒ `max_attempts == 1`. |
| `RETRY_VALUES` | `max_attempts ≥ 1`; `backoff.initial > 0`; `multiplier ≥ 1.0`; `max ≥ initial`. |
| `ATTEMPT_TIMEOUT` | `attempt_timeout ≤ timeout`. |
| `WAIT_LT_TIMEOUT` | `wait_for_responder < timeout`. |
| `PROGRESS_INTERVAL` | `progress_interval ≥ 5s` [SD] and `< timeout`. (SDKs send progress immediately, coalesced to ≤ 1/s, §18.7; the 5 s floor leaves margin for coalescing and network/backend latency.) |
| `SCOPE_IDENTITY_ONLY` | `idempotency.scope` may only reference identity variables (`client`, `user`, `tenant`, `op`), never `request` — scopes must be recomputable for attach/cancel, which have no request. |
| `STREAM_OPTIONS_STREAMING_ONLY` | `stream` options on a `REQUEST_RESPONSE` op ⇒ **warning** (ignored). |
| `STREAM_ALO` | streaming ⇒ `AT_MOST_ONCE`. |
| `ERRORS_RESOLVE` | every `errors` entry resolves to a message type in the pool; no duplicates. |
| `QUOTA_DEFINITION` | RATE ⇒ `rate_per_second > 0`, `burst ≥ 1`; CONCURRENCY ⇒ `max_in_flight ≥ 1`. |
| `REDELIVERIES_ALO_ONLY` | `max_redeliveries` set on an `AT_MOST_ONCE` op ⇒ warning (ignored). |
| `TOKEN_FORWARD` | none (any op may set it); warning if the op has `expose` containing a label whose listener has `accept_user_auth: false`. |

### 9.7 Breaking-change rules

The checker compares the previous latest revision (old) with the candidate (new), over every type **reachable** from any op's request, response, declared errors, and from those types' fields, plus every service/rpc of the package. Rules (stable codes; model: buf's `WIRE_JSON` category, slightly stricter on types [SD]):

| Code | Breaking when |
|---|---|
| `MESSAGE_DELETED` | a reachable message no longer exists. |
| `FIELD_DELETED` | a field is removed and its number is not reserved **and** its name is not reserved. |
| `FIELD_NUMBER_REUSED` | a field number reserved/removed before is reused with different name or type. |
| `FIELD_TYPE_CHANGED` | scalar type, message type (full name) or enum type of a field changed. |
| `FIELD_CARDINALITY_CHANGED` | singular ↔ repeated ↔ map, or explicit-presence (`optional`) changed. |
| `FIELD_NAME_CHANGED` | `name` or `json_name` changed (JSON compatibility). |
| `FIELD_ONEOF_CHANGED` | a field moved into, out of, or between oneofs. |
| `ENUM_DELETED` | a reachable enum no longer exists. |
| `ENUM_VALUE_DELETED` | a value removed without reserving its number and name. |
| `ENUM_VALUE_CHANGED` | a value's name for a given number changed. |
| `RPC_TYPES_CHANGED` | an rpc's request or response type changed. |
| `EXCHANGE_PATTERN_CHANGED` | `stream` keywords changed. |
| `DISPATCH_CHANGED` | effective dispatch changed (UNICAST ↔ BROADCAST). [SD] |
| `RPC_DELETED` | an rpc or service is removed while it has live registrations or in-flight calls (§9.10). Removal is otherwise allowed and recorded. |

Non-breaking (allowed): adding messages, fields, enum values, rpcs, services; changing any other option (timeouts, retries, delivery mode, idempotency, authz, expose, errors…), subject to §9.6; marking deprecated. Policy changes apply to new calls only.

### 9.8 Responder compatibility at registration

A `Register` frame (§23.4) carries the responder's **canonical descriptor set** of its contract (as embedded by codegen) and its content hash. Ostrel caches descriptor sets by hash. A registration is accepted only if, for the latest revision `L` of that contract and the responder's set `R`:

- every op being registered exists in both `L` and `R` with identical request/response type names and exchange pattern; and
- `breaking_check(old=R, new=L)` passes **or** `breaking_check(old=L, new=R)` passes (the responder is an older compatible revision, or a newer additive one).

Otherwise the registration is rejected with `INCOMPATIBLE_CONTRACT` and the list of violations. Unknown fields are preserved end-to-end on the protobuf path, so mixed revisions interoperate.

### 9.9 Startup re-validation

At node startup (and whenever a revision is loaded), every op's effective policy is re-resolved against the current config. Ops that now violate caps or semantic rules are marked **INVALID** (§7.3). Ops whose `expose` labels are no longer servable are also INVALID for that label only (calls via other listeners still work).

### 9.10 Lifecycle: deprecation, removal, deletion

- **Deprecation**: via standard `deprecated` option in a new revision. Effects: gRPC `Accepted` frame carries `deprecated: true`; HTTP responses carry `Deprecation: true` [SD header name per RFC 9745]; SDKs log a WARN once per op per process; metric `ostrel_deprecated_calls_total{op}`.
- **Removing an rpc/service** in a new revision is allowed only if `members(op)` is empty and no non-terminal call exists for the op (checked via backend at push time). Otherwise `RPC_DELETED`.
- **Deleting a contract** (`DELETE /api/v1/contracts/{package}`, admin): same conditions for all its ops; deletes all revisions; recorded in the audit log and the global change sequence.

### 9.11 Unknown fields

- Protobuf payloads: unknown fields are **passed through untouched** (a caller slightly ahead of the registry still works). Validation never fails solely on unknown fields.
- JSON payloads (HTTP edge): unknown JSON keys are **rejected** (`REJECTED/INVALID_ARGUMENT`) unless the op sets `json_unknown_fields: IGNORE`.

### 9.12 Request/response validation

"Schema validation" means: (1) the payload decodes against the message descriptor of the call's snapshotted revision (protobuf binary; or JSON via the proto3 JSON mapping); (2) size limits; (3) **[SD]** the following `buf.validate` (protovalidate) standard constraints, if present on fields, are enforced natively: `required`, string `min_len`/`max_len`/`pattern`/`in`/`not_in`, integer and float `gt`/`gte`/`lt`/`lte`/`const`, `repeated.min_items`/`max_items`, `enum.defined_only`, bytes `min_len`/`max_len`. Other protovalidate rules (CEL-based custom constraints) are ignored in v1 with a registration **warning**. Requests are validated by the node at admission; results by the node receiving them in `complete` (failure → `RESPONDER_FAILED` with detail `INVALID_RESPONSE`); stream items per §16.6.

---

## 10. Op Policy — full field reference

### 10.1 Table

"Cluster" = settable in `defaults.op_policy`; "IDL" = settable in `(ostrel.op)` / `(ostrel.service_defaults)`; "Caller" = callers may tighten; "Cap" = bounded by `caps`.

| Field | Built-in default | Cluster | IDL | Caller | Cap |
|---|---|---|---|---|---|
| `dispatch` | `UNICAST` | yes | yes | no | — |
| `delivery` | `AT_MOST_ONCE` | yes | yes | no | — |
| `timeout` | 30s [SD] | yes | yes | shorter only | `max_timeout` |
| `attempt_timeout` | none | yes | yes | no | `max_attempt_timeout` |
| `wait_for_responder` | 0 | yes | yes | shorter only [SD] | `max_wait_for_responder` |
| `idempotency.key_field` / `key_header` | none | no (per-op only) | yes | key value only | — |
| `idempotency.window` | 1h [SD] | yes | yes | no | `max_dedup_window` |
| `idempotency.scope` | see §14.3 | yes | yes | no | — |
| `idempotency.max_cached_result_bytes` | 256KiB [SD] | yes | yes | no | `max_cached_result_bytes` |
| `retry.max_attempts` | 1 | yes | yes | fewer only | `max_retry_attempts` |
| `retry.backoff` | 200ms ×2.0, max 10s, FULL jitter [SD] | yes | yes | no | — |
| `retry.retry_on` | [] | yes | yes | no | safety rule |
| `retry.prefer_different_responder` | true | yes | yes | no | — |
| `max_redeliveries` | 3 [SD] | yes | yes | no | `max_redeliveries` |
| `errors` | [] | no | yes | no | — |
| `authz.call` / `serve` / `cancel` | `auth.authz.default_*` | via `auth.authz` | yes | no | — |
| `expose` | `["internal"]` | yes | yes | no | servability |
| `group_selection` | `ANY` | yes | yes | target group (TARGETED) | — |
| `collect` | `ALL` | yes | yes | no | — |
| `stream.window_items` | 64 | yes | yes | no | `max_stream_window_items` |
| `stream.window_bytes` | 1MiB [SD] | yes | yes | no | `max_stream_window_bytes` |
| `stream.max_item_bytes` | 1MiB [SD] | yes | yes | no | `max_item_bytes` |
| `stream.max_items` | unlimited | yes | yes | no | — |
| `stream.idle_timeout` | 5m [SD] | yes | yes | no | `max_idle_timeout` |
| `stream.validate_items` | true | yes | yes | no | — |
| `progress_interval` | none | yes | yes | no | — |
| `quotas` | [] (plus cluster `quotas`) | separate (§26) | yes | no | — |
| `max_request_bytes` | 1MiB | yes | yes | no | `max_request_bytes` |
| `max_response_bytes` | 1MiB | yes | yes | no | `max_response_bytes` |
| `group_max_in_flight` | unlimited | yes (+ per-group overrides) | yes | no | `max_group_max_in_flight` |
| `result_retention` | 15m [SD] | yes | yes | no | `max_result_retention` |
| `encrypt_payloads` | false | yes | yes | no | — |
| `inspectable` | false | yes | yes | no | — |
| `log_payloads` | false | yes | yes | no | — |
| `json_unknown_fields` | `REJECT` | yes | yes | no | — |
| `forward_token` | false | yes | yes | no | — |

### 10.2 Policy snapshot

At admission, the node serializes the effective policy (after caller tightening) into the call record (`policy` field, protobuf `ostrel.internal.v1.PolicySnapshot` [SD]) together with the contract revision number and content hash. Because the group is not always known at admission (`ANY` selection, unassigned queues), the snapshot carries `group_max_in_flight` as a **map** `{default, per_group: {group → limit}}` resolved from the op policy and `config.groups.overrides`; the limit for a group is looked up when an invocation is claimed. Every later decision about that call (retries, redelivery, dedup behaviour, stream limits, retention) uses the snapshot, never the current registry state.

### 10.3 Caller tightening

Call options that callers may set (gRPC `CallHeader`, HTTP headers, SDK builder):

| Option | Rule |
|---|---|
| `timeout` | `min(caller, policy.timeout)`; values ≤ 0 → `REJECTED/INVALID_ARGUMENT`. |
| `wait_for_responder` | `min(caller, policy.wait_for_responder)` [SD]. |
| `max_attempts` | `min(caller, policy.retry.max_attempts)`, minimum 1. |
| `target_group` | allowed only when `group_selection.mode = TARGETED`; if the op defines a `target` expression, the caller's value must equal the computed group (§11.4); otherwise `REJECTED/INVALID_ARGUMENT`. |
| `idempotency_key` | required when `key_header` mode (§14.2); ignored with a warning when `key_field` mode. |

Looser values are clamped silently to the policy (the effective values are returned in the `Accepted` frame so callers can see them).

---

## 11. Call model & lifecycle

### 11.1 Admission pipeline (all exchange patterns)

On receiving a call (gRPC `CallHeader`, HTTP request), the node performs, in order. Any failure ends the call immediately with the given outcome, and nothing is written to the backend except where stated:

| # | Step | Failure outcome |
|---|---|---|
| 1 | Authenticate client token (if listener requires) | `REJECTED/UNAUTHENTICATED` |
| 2 | Authenticate on-behalf-of user token (if present, or if listener has `require_client_auth: false`) and compute **attributes** and **tenant** (§25) | `REJECTED/UNAUTHENTICATED` |
| 3 | Resolve op in the latest revision; check op is VALID and exposed on this listener (`expose` ∩ listener labels ≠ ∅) | `REJECTED/NOT_FOUND` (also used for not-exposed, to avoid leaking op existence) [SD] or `REJECTED/POLICY_INVALID` |
| 4 | Check exchange pattern/dispatch supported by this listener | `REJECTED/UNSUPPORTED` |
| 5 | Size limit of the first payload; decode & validate (§9.12) | `REJECTED/PAYLOAD_TOO_LARGE`, `REJECTED/INVALID_ARGUMENT` |
| 6 | Validate custom metadata (§23.2.3) | `REJECTED/INVALID_ARGUMENT` |
| 7 | Evaluate `authz.call` (CEL) | `REJECTED/PERMISSION_DENIED` |
| 8 | Resolve Op Policy snapshot incl. caller tightening; compute `deadline = now_backend + timeout`; compute dedup scope and key (§14); compute group target (TARGETED) | `REJECTED/INVALID_ARGUMENT` (e.g. missing idempotency key) |
| 9 | LOCAL-mode quotas (§26.3) | `THROTTLED` |
| 10 | `backend.admit(NewCall)` — atomically: EXACT-mode quotas, dedup claim, call record creation, `Dispatch` watchdog entry (§19.3). `call_id` is generated by the node **before** `admit`, and `admit` is idempotent by `call_id`. | `THROTTLED`, `IDEMPOTENCY_CONFLICT`, or attach (§14.5); backend failures see below |
| 11 | Dispatch (§11.5) | — |

Steps 1–9 never write to the backend. `REJECTED` and `THROTTLED` therefore never create call records or dedup records.

**Backend failures during admission.** If `admit` fails, the node retries it with the **same `call_id`** (idempotent) within its retry budget (§19.5). If it still cannot get an answer:
- if the adapter can **prove** the request was never executed (e.g. no connection, the command was never sent), the call ends `UNAVAILABLE` (executed `NO`, no call record) — retry-safe;
- otherwise (ambiguous: the command may have run), the call ends `INTERNAL` with `detail_code: BACKEND_AMBIGUOUS`, executed `UNKNOWN`, and the `call_id` is returned so the caller can attach once the backend is back. Ostrel never auto-retries such a call.
The same rule applies to a failed `dispatch` after a successful `admit`, except that a call record exists: the node leaves it to the `Dispatch` watchdog (§11.5), which completes the dispatch, and the caller simply keeps waiting (or re-attaches).

"now_backend": nodes obtain backend time via `now()` and maintain an offset (`backend_now − local_now`) refreshed every 10 s [SD]; deadlines are computed with the offset-corrected clock and re-checked inside the backend for expiry.

### 11.2 Exchange patterns

| Pattern | Caller sends | Responder sends | Dispatch | Delivery | Retries / dedup / re-attach |
|---|---|---|---|---|---|
| `REQUEST_RESPONSE` | 1 message | 1 message or error | UNICAST or BROADCAST | AMO or ALO | yes |
| `REQUEST_STREAM` | 1 message | 0..n items, then final outcome | UNICAST | AMO | no |
| `STREAM_REQUEST` | 0..n items, half-close | 1 message or error | UNICAST | AMO | no |
| `CHANNEL` | 0..n items | 0..n items, final outcome | UNICAST | AMO | no |

### 11.3 Dispatch

`dispatch` is fixed per op in the contract (callers cannot choose):
- **UNICAST**: the call (each attempt) is delivered to one responder registration in one group chosen by group selection (§11.4).
- **BROADCAST**: the call is delivered to one responder registration in **each** group of the membership snapshot (§15).

### 11.4 Group selection (unicast)

`members(op)` returns, per group: number of live registrations and the sum of their last advertised free credits.

| Mode | Selection |
|---|---|
| `ANY` (default) | Uniformly random among groups with ≥1 live registration **and** advertised credits > 0; if none has credits, uniformly random among groups with ≥1 live registration. [SD weighting] |
| `PREFERRED` | First group in `preferred` order with ≥1 live registration and credits > 0; else first with ≥1 live registration; groups not in the list are never used. |
| `TARGETED` | The group is the value of `group_selection.target` (CEL string, e.g. `"'tenant-' + tenant"`) if set, otherwise the caller's `target_group` call option (REQUIRED; absence → `REJECTED/INVALID_ARGUMENT`). If `target` is set and the caller also passes a `target_group` **different** from the computed one → `REJECTED/INVALID_ARGUMENT` (prevents escaping tenant pinning); an equal value is accepted. |

If no group is selectable (no live registrations), see §11.5. Group selection is re-run for every retry attempt of a unicast call (but not for redelivery, which stays in the attempt's group) [SD].

### 11.5 Waiting and dispatch algorithm

Let `W = policy.wait_for_responder` (after tightening), `wait_until = min(admitted_at + W, deadline)`.

**General rules**

- **Pre-claim outcomes are attempt outcomes.** `NO_RESPONDERS` and `OVERLOADED` produced at dispatch time, at queue expiry or at wait expiry are outcomes of the attempt being dispatched (attempt 1, or the retry attempt). They always go through the retry algorithm (§13.3), via `resolve(Fail{…}, next)`: retry (→ `BACKOFF`) or final.
- **Dispatch watchdog.** `admit` creates a `Dispatch` expiry entry at `admitted_at + housekeeping.dispatch_grace`. Every transition out of `ADMITTED` removes it. If the admitting node dies or stalls between `admit` and `dispatch`/`wait`, the `Dispatch` reaper on any node runs this algorithm for the call in **reaper-driven** mode (below). A call can therefore never stay `ADMITTED`.
- **Node-driven vs backend-driven waiting** (L30):
  - `AT_MOST_ONCE` waits (unicast and broadcast) are **node-driven**: the admitting node holds an in-memory waiter that watches membership (`Membership` notifications + polling) and dispatches as soon as a usable group appears. The call record is `WAITING` with a `Wait` expiry that the waiting node keeps re-scheduling (`wait(…, recheck_at = now + 2 × wait_recheck_interval)`) every `wait_recheck_interval` as a liveness lease. If the node dies, the entry fires within `2 × wait_recheck_interval` and the `Wait` reaper takes over with the backend-driven recheck below (dispatch if members exist; at `wait_until` → `NO_RESPONDERS` → §13.3).
  - `AT_LEAST_ONCE` waits are **backend-driven**: unicast waits as a queued invocation (below); broadcast waits as `WAITING` with a `Wait` expiry re-scheduled every `housekeeping.wait_recheck_interval` until `wait_until`. Each time the `Wait` reaper claims it, it re-checks membership: members → snapshot and dispatch; none and `now < wait_until` → re-schedule; otherwise `NO_RESPONDERS` (→ §13.3). The admitting node additionally dispatches immediately on `MembershipChanged` (fast path); `dispatch` is precondition-checked, so only one dispatch succeeds.
  - **Reaper-driven** handling (watchdog, or any reaper needing to wait) never holds in-memory waiters: it uses the backend-driven recheck mechanism for both delivery modes [SD].

**Unicast**
1. Select a group (§11.4).
2. **No live registrations for the op (or the target group):**
   - `W = 0` → attempt outcome `NO_RESPONDERS` (→ §13.3).
   - `AT_MOST_ONCE`, `W > 0` → node-driven wait (`wait` transition → `WAITING`). When a group appears, continue at step 3; at `wait_until` → `NO_RESPONDERS` (→ §13.3).
   - `AT_LEAST_ONCE`, `W > 0` → the invocation is enqueued with queue expiry at `wait_until`: for `TARGETED` into the target group's queue; for `ANY` into the op's **unassigned queue**, claimable by any group's registrations; for `PREFERRED` into the unassigned queue with `allowed_groups = preferred` (only registrations of those groups may claim it; whichever preferred group appears first wins [SD]). Claimers take it as soon as an eligible registration appears.
3. **Live registrations exist:** if the selected group's advertised credits are 0 and `W = 0` → attempt outcome `OVERLOADED` (→ §13.3). Otherwise `dispatch()` enqueues the invocation in the group queue with queue expiry at `max(wait_until, now + housekeeping.claim_grace)` (advertised credits are approximate; the grace prevents spurious `OVERLOADED`).
4. **Queue expiry** (unclaimed): the `Queue` reaper removes the invocation and produces attempt outcome `OVERLOADED` if the group (or, for the unassigned queue, any group allowed by the invocation's `allowed_groups`) has live registrations, else `NO_RESPONDERS` (→ §13.3). Executed `NO` for that attempt. **Precedence:** if the **backend clock** says `now ≥ deadline` when the entry is handled (`resolve(QueueExpired | WaitExpired)` returns `Stale` in that case), the handler does nothing but `ack` and the call-deadline handling (§11.9) decides the outcome (`DEADLINE_EXCEEDED`), so redeliveries whose queue expiry equals the deadline end deterministically. The same precedence applies to `Wait` expiry (node-driven or reaper-driven): once `now ≥ deadline`, only the deadline handling decides.

**Broadcast:** wait as above (node-driven for AMO, backend-driven for ALO) until ≥1 group has a live registration or `wait_until`; then take the membership snapshot and enqueue one branch invocation per group (§15). If the wait ends with zero groups, the call-level attempt outcome is `NO_RESPONDERS` (→ §13.3: a retry re-takes the snapshot after backoff).

**Retries** (`RetryDue`, §22.2) re-run steps 1–3 with no waiting (`W` is considered elapsed): if no group is usable, the new attempt immediately ends `NO_RESPONDERS`/`OVERLOADED` (→ §13.3). Broadcast branch retries stay in their group; if that group has no live registrations the branch attempt ends `NO_RESPONDERS`.

**Group concurrency** (`group_max_in_flight`, §26.4) is enforced at claim time, not at dispatch: queued invocations wait until a slot is free or their queue expiry (→ `OVERLOADED`).

### 11.6 Delivery modes

- **AT_MOST_ONCE** (default; all exchange patterns): an invocation is removed from the queue when claimed. If the attempt's lease expires, the attempt ends `RESPONDER_LOST` and it is never redelivered. Retries only for outcomes in the safe list (§13.2).
- **AT_LEAST_ONCE** (request-response only; requires idempotency): the attempt stays recorded as in flight until a result is completed. If the attempt lease expires before completion, the call is **redelivered** to the same group (new attempt number, same call_id and idempotency key) as long as the deadline allows and `max_redeliveries` is not exhausted (§13.6). First completion wins; later completions of older attempts are acknowledged and discarded.

### 11.7 Call record

Stored in the backend; key fields (protobuf `ostrel.internal.v1.CallRecord` [SD]):

| Field | Description |
|---|---|
| `call_id` | `c_` + UUIDv7 |
| `op_id`, `contract`, `revision`, `content_hash` | snapshot |
| `exchange_pattern`, `dispatch`, `delivery` | snapshot |
| `policy` | `PolicySnapshot` (§10.2) |
| `tenant`, `scope` | tenant and dedup scope (scope always computed, used for attach/cancel authz) |
| `client_id`, `user_subject` | identities (attributes copied as needed for forwarding) |
| `forward` | attributes + optional raw token (encrypted if `encrypt_payloads`; dropped at terminal) to deliver to responders |
| `dedup_ref` | `(op, scope_hash, key_hash)` or none |
| `admitted_at`, `deadline`, `wait_until` | backend timestamps |
| `state` | see §11.8 |
| `cancel` | `{requested_at, reason, by}` or none |
| `attempts[]` | `{attempt, branch, group, reg_id, session_id, node_id, claimed_at, lease_expires_at, stopping?: {reason, since}, outcome, executed, ended_at}` |
| `current_attempt` | per branch: the attempt number most recently assigned — by first dispatch, `RetryAt`/`StopAndRetryAt` (advanced at scheduling time), or `Redeliver` (§13.5) |
| `retries`, `redeliveries` | per branch: counters; `retries` limits `max_attempts`, `redeliveries` limits `max_redeliveries` (§13.3, §13.6) |
| `user_issuer` | issuer of the on-behalf-of identity, if any (with `user_subject` above; CEL `call.*`, §25.6) |
| `pending_outcome` | per branch/call: outcome decided while attempts are stopping (§11.10) |
| `decided_outcome` | broadcast: call-level outcome + branch snapshot once decided (§15.4) |
| `stop_grace`, `group_limits` | scalar fields readable by backend scripts: `stop_grace` copied from cluster config at admission (§11.11); `group_limits` from the policy snapshot (§26.4) |
| `branches[]` | broadcast only: `{group, state, outcome, attempts}` |
| `progress` | last `{percent, message, at}` |
| `outcome` | final `Outcome` (§12) once terminal |
| `result_ref` | pointer to stored result payload (if any) |
| `trace` | `traceparent`, `tracestate`, `baggage` of the call span |
| `metadata` | custom metadata (§23.2.3) |
| `caller_node` | node holding the original caller stream (streams; fast-path notifications) |
| `expires_at` | for sweeping after terminal: `completed_at + max(result_retention, remaining dedup window)` |

### 11.8 Call states

```
                 ┌───────────── cancel / deadline ──────────────┐
 ADMITTED ──▶ WAITING ──▶ QUEUED ──claim──▶ RUNNING ──complete──▶ COMPLETED
                 │           │   ◀──retry/redelivery── BACKOFF ◀──┤
                 │           └──expiry──▶ (attempt NO_RESPONDERS/OVERLOADED) ──▶ §13.3 ──▶ BACKOFF or COMPLETED
                 └──expiry──▶ (NO_RESPONDERS) ──▶ §13.3 ──▶ BACKOFF or COMPLETED
```
(Appendix E.1 is the authoritative transition table.)

- `ADMITTED`: record created, not yet dispatched (transient).
- `WAITING`: waiting for a live registration (unicast-AMO and broadcast-AMO: node-driven; broadcast-ALO and reaper-driven waits: backend-driven, §11.5).
- `QUEUED`: an invocation is enqueued, unclaimed.
- `RUNNING`: an attempt is claimed by a registration and leased.
- `BACKOFF`: waiting for the next retry attempt at `retry_at` (indexed as `RETRY_DUE`; any node's reaper dispatches it).
- `COMPLETED`: terminal, `outcome` set. Entering `COMPLETED` (call or branch) atomically deletes all of its queued invocations, expiry entries, group-concurrency and quota slots.
- `cancel` is an orthogonal flag (`CANCEL_REQUESTED`) on any non-terminal state; `RUNNING` attempts may additionally be **stopping** (§11.10).
- `ADMITTED` is always transient: the `Dispatch` watchdog (§11.5) and the `CallDeadline` reaper both handle it.

Broadcast calls have per-branch states with the same values; the call is `RUNNING` while any branch is non-terminal (§15).

### 11.9 Deadlines and attachments

- The **call deadline** is `admitted_at + timeout` of the call's original admission. It is sent to responders in the invocation (`deadline`), so handlers can stop early.
- Every party waiting on a call is an **attachment** with its own deadline: the original caller's equals the call deadline; a dedup duplicate (§14.5) or a re-attach has `its own admission time + its (tightened) timeout`. Attachments are node-local waiters (no backend record [SD]); when an attachment's deadline passes, that party gets `DEADLINE_EXCEEDED` (with the call's current `executed` value) and stops waiting — except broadcast call-deadline attachments (see below). The call itself is not affected.
- When the **call deadline** passes (the `CallDeadline` reaper, on any node):
  - if the call (or a broadcast branch) is `ADMITTED`, `WAITING`, `QUEUED` or `BACKOFF`: queued invocations are removed atomically and it becomes `COMPLETED(DEADLINE_EXCEEDED)` with `executed` per §12.5;
  - if `RUNNING`: the running attempt enters **stopping** (§11.10) with pending outcome `DEADLINE_EXCEEDED` (reason `DEADLINE`). For unicast calls, attachments whose deadline equals the call deadline get `DEADLINE_EXCEEDED` immediately; for broadcast calls the deadline decides the call-level outcome (`OK`/`INCOMPLETE` with all branch outcomes, §15.4), and call-deadline attachments wait for that decided `Final`. To make this prompt, **any node whose attachment timer fires at the call deadline itself invokes the deadline transition** (`resolve(Deadline)`, idempotent and checked against backend time) instead of waiting for a reaper; the `CallDeadline` reaper remains the fallback. If that `resolve` returns `Stale` (backend clock not yet past the deadline, or another node is handling it), the node re-reads the call and retries every `poll_interval` until a pending or decided outcome exists (or the call is terminal); then it simply waits for the `Final`. The same applies to unicast calls (the attachment gets `DEADLINE_EXCEEDED` either way). No retry or redelivery happens after the call deadline.
  - if an older attempt is still stopping while the current one is queued/backoff: see §11.10 step 5.
- Streaming calls end at the deadline with final outcome `DEADLINE_EXCEEDED` delivered to both sides (the responder is cancelled; §11.10 still bounds its stop).

### 11.10 Stopping attempts

Whenever Ostrel ends a **running** attempt by its own decision — call deadline, cancel (§17), attempt timeout (§13.4), progress timeout (§18.7), or collect policy satisfied (§15.4) — the attempt becomes **stopping**. One model applies to every stopping attempt, current or not:

1. The attempt is marked `stopping{reason, since}` in the call record (its `AttemptTimeout` and `Progress` expiry entries are removed; its lease continues) and a cancel is sent to its responder: fast path `CancelAttempt` notification, and guaranteed path — **every** heartbeat ack for a stopping attempt returns `CANCEL_REQUESTED{reason}` (§18.1), whatever the reason.
2. If `stop_grace` is configured (§11.11), a `StopGrace` expiry entry is set at `now + stop_grace` (the backend uses the `stop_grace` value stored on the call at admission).
3. If a retry follows (only possible for attempt/progress timeouts under §13), the core uses `Next::StopAndRetryAt(ts)`: **atomically** the attempt is marked stopping (keeping its lease and group slot), the branch's `current_attempt` advances to n+1 immediately (state `BACKOFF`, `RetryDue` at `ts`). The stopping attempt is now non-current: it keeps running, it can still **win** with `OK`/non-retryable `APP_ERROR` (§13.5), and any other end of it (cancel ack, failure, lease expiry, `StopGrace`) ends that attempt without a retry decision or redelivery — subject only to the completion rule in step 5.
4. Otherwise the call/branch records a **pending outcome** (the decided outcome: `DEADLINE_EXCEEDED`, `CANCELLED`, `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT`, `RESPONDER_FAILED/PROGRESS_TIMEOUT`, or `CANCELLED/COLLECT_SATISFIED` for a branch) and stays `RUNNING`.
   - 4a. **General rule:** a winning `OK`/non-retryable declared `APP_ERROR` (§13.5) is final immediately. **Any other final outcome** of a call/branch (e.g. attempt n+1 ends with a non-retryable failure, `Queue` expiry or no usable group, or redeliveries are exhausted) that arises **while another attempt of that call/branch is still live** does not complete it: it becomes the pending outcome, and the remaining live attempts are made stopping (if not already).
   - 4b. **Precedence:** the first pending outcome set on a call/branch wins; later stop reasons (e.g. a cancel after the deadline, or the deadline after a cancel) do not replace it — **except** that an explicit cancel replaces a pending `ATTEMPT_TIMEOUT`/`PROGRESS_TIMEOUT` outcome (not yet delivered to anyone), so that attachments, `GetCall`, cancel responses and dedup duplicates all consistently see `CANCELLED`. In every case the later stop's reason is forwarded to already-stopping attempts (`CancelAttempt` with the new reason).
5. **Completion rule (applies to the end of every attempt, current or not):** a call/branch with a pending outcome becomes `COMPLETED` as soon as it has **no live attempt** left (no claimed attempt that has not ended; queued invocations were already deleted when the pending outcome was set), i.e. when the last live attempt ends: a winning `OK`/non-retryable declared `APP_ERROR` makes that result final (cached for dedup, §14.6); otherwise, when the last stopping attempt acknowledges the cancel, fails, loses its lease, or hits `StopGrace` (attempt marked `GONE`: heartbeats get `GONE`, the SDK aborts the handler and stops heartbeating it), the pending outcome becomes final. This also holds when cancel or the deadline arrives while the current attempt is merely queued or in backoff but an older attempt is still stopping: the queued invocation is deleted, but completion waits for the stopping attempt.
6. The dedup record stays `IN_FLIGHT`, and group-concurrency and quota slots stay held, until step 5 completes.
7. Attachments: for call-deadline stops of **unicast** calls, attachments with that deadline already got `DEADLINE_EXCEEDED` (broadcast: §15.4); for cancels, all attachments already got `CANCELLED` (§17.3); for attempt/progress timeouts and collect stops, attachments keep waiting for the final outcome (within their own deadlines).

### 11.11 `stop_grace` (optional bound)

L32/L33 hold the dedup record until the responder finishes, acknowledges the cancel, or loses its lease. A handler that ignores cancellation but keeps heartbeating would therefore hold a call (dedup record, quota and group slots) until it finishes. `housekeeping.stop_grace` is an **optional** bound [SD]: **default unset** (strict L32/L33 behaviour). When set (recommended in production: e.g. 5 m), a stopping attempt older than `stop_grace` is treated as gone — which may release the dedup record while a non-pre-emptible handler is still executing. This trade-off is listed for product sign-off (§33.2). Without `stop_grace`, lost records are still cleaned up: `IN_FLIGHT` dedup records whose call record no longer exists, and quota slots whose call record is missing or terminal, are treated as absent (§14.4, §26.2); group slots expire with attempt leases. The `stop_grace` value in effect is copied from the cluster config onto the call record at admission.

---

## 12. Outcomes

### 12.1 Outcome structure

```proto
message Outcome {
  OutcomeCode code = 1;
  Executed executed = 2;          // EXECUTED_UNSPECIFIED, NO, YES, UNKNOWN
  RejectReason reject_reason = 3; // only for REJECTED
  AppError app_error = 4;         // only for APP_ERROR
  string detail = 5;              // sanitized human-readable detail (§12.6)
  string detail_code = 6;         // machine code, e.g. "INVALID_RESPONSE", "PROGRESS_TIMEOUT", "DRAIN_TIMEOUT"
  uint32 attempts = 7;            // attempts made
  google.protobuf.Duration retry_after = 8;   // hint for THROTTLED / OVERLOADED / NO_RESPONDERS
  string call_id = 9;             // empty for REJECTED/THROTTLED (no call created)
}
message AppError {
  string type = 1;                // fully-qualified declared error message name
  bytes payload = 2;              // encoded declared error message
  bool retryable = 3;
  string message = 4;             // optional human message from the handler
}
```

### 12.2 Outcome catalogue

Legend — *Level*: A = attempt-level (produced by a responder attempt), C = call-level only. *Executed*: of the attempt/call. *Dedup*: effect on the dedup record when this is the call's **final** outcome (§14.6). *Retry*: whether it may trigger a retry when listed in `retry_on` (§13).

| Code | Level | Meaning | Executed | Dedup (final) | Retry-eligible |
|---|---|---|---|---|---|
| `OK` | A | Handler returned success. | YES | cache result | — |
| `APP_ERROR` (non-retryable) | A | Handler returned a declared error. Deterministic. | YES | cache error | never |
| `APP_ERROR` (retryable) | A | Handler returned a declared error with `retryable=true`, vouching nothing was committed. | NO (vouched) | release | `APP_ERROR_RETRYABLE` (AMO & ALO) |
| `REJECTED` | C | Refused before dispatch (see reasons). | NO | no record | never |
| `THROTTLED` | C | A caller quota rejected admission (§26). | NO | no record | `THROTTLED` (AMO & ALO) |
| `OVERLOADED` | C/A | Registrations exist but none claimed the invocation before its queue expiry (capacity or group concurrency). | NO | release | `OVERLOADED` (AMO & ALO) |
| `NO_RESPONDERS` | C/A | No live registration within `wait_for_responder` (or zero groups for broadcast). | NO | release | `NO_RESPONDERS` (AMO & ALO) |
| `UNAVAILABLE` [SD] | C | Backend unreachable and the adapter **proves** the admission was never executed (§11.1). Nothing delivered, no record. | NO | no record | `UNAVAILABLE` (AMO & ALO) — adding it to the AMO-safe set is pending product sign-off (§33.2) |
| `RESPONDER_LOST` | A | Attempt lease expired (responder silent: process died, network partition). | UNKNOWN | release | `RESPONDER_LOST` (ALO only); ALO redelivery first (§13.6) |
| `RESPONDER_FAILED` | A | Handler threw/crashed in a live process; reply failed schema validation (`INVALID_RESPONSE`); undeclared error type; missed `progress_interval` (`PROGRESS_TIMEOUT`); responder drain timeout (`DRAIN_TIMEOUT`). | UNKNOWN | release | `RESPONDER_FAILED` (ALO only) |
| `DEADLINE_EXCEEDED` | C/A | Call deadline passed (call-level, §11.9), `attempt_timeout` passed (attempt-level, `detail_code: ATTEMPT_TIMEOUT`, §13.4), or stream idle timeout (`IDLE_TIMEOUT`). Running attempts stop per §11.10. | NO / UNKNOWN | release (after the stop completes, §11.10) | attempt-level only: `ATTEMPT_TIMEOUT` [SD] (ALO only) |
| `CANCELLED` | C | Explicit cancel (§17), or a broadcast branch stopped because the collect policy was satisfied (`COLLECT_SATISFIED`). `executed` per §12.5. | NO / UNKNOWN | release (after the stop completes, §11.10) | never |
| `STREAM_INTERRUPTED` | C | A node under either side of a stream died, drained, or a Session carrying the stream dropped. | UNKNOWN | n/a | never |
| `INCOMPLETE` | C | Broadcast collect policy not satisfied; branch outcomes included. | per branches | cache full set | never (branches retry individually) |
| `IDEMPOTENCY_CONFLICT` | C | Same idempotency key (in scope) with a different request hash. | NO | unchanged | never |
| `RESULT_EXPIRED` | C | Duplicate/attach found the call completed but its result is not retained (too large to cache, or retention elapsed). Contains original final code in `detail_code`. | YES/UNKNOWN (of original) | unchanged | never |
| `INTERNAL` [SD] | C | Unexpected Ostrel error, or an ambiguous backend failure during admission (`BACKEND_AMBIGUOUS`, call_id returned for attach, §11.1), or undecryptable payload (`KEY_UNAVAILABLE`). | UNKNOWN | release (or unchanged if the record's state is unknown) | never |

`RetryOn` gains one [SD] value beyond the decided set: `ATTEMPT_TIMEOUT = 8` (ALO only).

### 12.3 REJECTED reasons

`UNAUTHENTICATED`, `PERMISSION_DENIED`, `INVALID_ARGUMENT`, `NOT_FOUND` (unknown op, not exposed on this listener, unknown call_id), `PAYLOAD_TOO_LARGE`, `UNSUPPORTED` (exchange pattern/dispatch/content type not supported on this listener), `POLICY_INVALID` (op marked INVALID, §7.3), `INCOMPATIBLE_CONTRACT` (registration only), `SDK_UNSUPPORTED` (SDK below support window, §30.9).

### 12.4 Application errors

- Declared in the op's `errors` list. Handlers return them via the generated typed error union; the SDK sends `AppError{type, payload, retryable, message}`.
- The receiving node validates: `type` is declared for the op (else → `RESPONDER_FAILED/UNDECLARED_ERROR`), payload decodes as that type (else → `RESPONDER_FAILED/INVALID_RESPONSE`).
- Any other exception/error escaping the handler → SDK reports `RESPONDER_FAILED` with sanitized detail.

### 12.5 Call-level executed

Per attempt: `OK`/non-retryable `APP_ERROR` → YES; retryable `APP_ERROR` → NO; claimed then lost/failed/timed-out/cancel-acked → UNKNOWN; never claimed → NO. The call's `executed` is the final attempt's value if YES; otherwise UNKNOWN if any attempt was UNKNOWN or YES; otherwise NO. For broadcast: per branch the same; call-level `executed` = YES if any branch YES, else UNKNOWN if any UNKNOWN, else NO.

### 12.6 Error detail sanitization

- `detail` strings from responders are truncated to 1 KiB [SD], control characters removed. Stack traces are never forwarded to callers; SDKs log them locally on the responder side.
- `detail` generated by Ostrel never contains: token contents, secret values, internal hostnames/IPs, backend error messages (these are logged with the call_id instead, and the caller gets a generic detail plus `call_id`).
- `REJECTED/PERMISSION_DENIED` details never reveal which CEL clause failed (logged at DEBUG on the node with call context).

---

## 13. Retries & redelivery

### 13.1 Policy fields

`retry.max_attempts` (total attempts including the first), `retry.backoff {initial, multiplier, max, jitter}`, `retry.retry_on`, `retry.prefer_different_responder`, `attempt_timeout`, `max_redeliveries`. Retries apply to `REQUEST_RESPONSE` ops only (unicast calls and individual broadcast branches).

### 13.2 Safety rule (registry-enforced, §9.6 `RETRY_SAFETY`)

| `retry_on` value | AT_MOST_ONCE | AT_LEAST_ONCE |
|---|---|---|
| `NO_RESPONDERS`, `THROTTLED`, `OVERLOADED`, `UNAVAILABLE`, `APP_ERROR_RETRYABLE` | allowed | allowed |
| `RESPONDER_LOST`, `RESPONDER_FAILED`, `ATTEMPT_TIMEOUT` | **rejected** | allowed |

Ostrel never retries an outcome where a handler might have run unless the op is `AT_LEAST_ONCE`. `REJECTED`, `IDEMPOTENCY_CONFLICT`, `CANCELLED`, non-retryable `APP_ERROR`, call-level `DEADLINE_EXCEEDED`, `INTERNAL` are never retried.

### 13.3 Retry algorithm

This algorithm is applied to **every** attempt-level outcome that is not `OK`/non-retryable `APP_ERROR`, including pre-claim outcomes produced at dispatch time, at queue expiry, at wait expiry, and when a `RetryDue` finds no usable group (§11.5). The core evaluates it and passes the result as `Next` to `complete`/`resolve`. When an attempt ends with outcome `o` and the call/branch is not terminal and not cancel-requested:

1. Map `o` to a `RetryOn` value (`APP_ERROR`+retryable → `APP_ERROR_RETRYABLE`; attempt-level `DEADLINE_EXCEEDED` → `ATTEMPT_TIMEOUT`; others by name).
2. For `AT_LEAST_ONCE` and `o = RESPONDER_LOST`: apply **redelivery** first (§13.6); only when redeliveries are exhausted continue here.
3. Eligible iff `RetryOn(o) ∈ retry_on` and `retries < max_attempts − 1`, where `retries` counts retries already scheduled for this call/branch (redeliveries are counted separately and never consume `max_attempts`, §13.6).
4. Delay `d` for retry number `k = retries + 1` (k = 1 for the first retry): `base = min(max, initial × multiplier^(k−1))`; `FULL` jitter → `uniform(0, base)`; `EQUAL` → `base/2 + uniform(0, base/2)`; `NONE` → `base`. If the outcome carried `retry_after`, `d = max(d, retry_after)`.
5. `retry_at = now + d`. The retry is started only if it can finish in time: with `attempt_timeout` set, require `retry_at + attempt_timeout ≤ deadline`; otherwise require `retry_at ≤ deadline − max(100 ms, 10% × timeout)` [SD]. If not satisfied, the outcome `o` becomes final.
6. Otherwise: the call/branch enters `BACKOFF` with a `RetryDue` expiry entry at `retry_at`, and `current_attempt` advances to n+1 in the same transition (the dispatch at `retry_at` must match it). The node that produced the outcome sets a local timer as a fast path; whichever node's reaper claims the `RetryDue` entry first (atomic claim) dispatches attempt number `current_attempt` (already advanced to the previous `current_attempt + 1` in step 6) (re-running group selection for unicast; same group for broadcast branches).
7. Retries keep the same `call_id`, branch and idempotency key; the attempt number increments. Invocations carry `attempt`.
8. `prefer_different_responder`: the new invocation carries `avoid_session` = the session of the previous attempt (if any). A claim by that session is skipped while the invocation is younger than 1 s [SD] (so it goes elsewhere if another registration has credits, but never starves).

`THROTTLED` and proven-`UNAVAILABLE` happen before a call record exists (admission). If eligible, the **node retries admission in memory** with the same backoff, **reusing the same `call_id`** (admit is idempotent), bounded by the caller's deadline; if the node dies the caller sees a transport error and the SDK applies its own reconnect/resubmit logic (§30.4) [SD].

### 13.4 Attempt timeout

If `attempt_timeout` is set, each claimed attempt has an `AttemptTimeout` expiry at `claimed_at + attempt_timeout`. On expiry the attempt becomes **stopping** (§11.10) with outcome `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` (executed UNKNOWN) and §13.3 is evaluated:
- retry eligible (`ATTEMPT_TIMEOUT ∈ retry_on`, ALO only) → `Next::StopAndRetryAt(retry_at)` (§11.10 step 3): the timed-out attempt becomes stopping and non-current in the same transition that schedules attempt n+1, and may still win with a late `OK`/declared error (§13.5);
- not eligible (always the case for AMO) → the call/branch stays `RUNNING` with pending outcome `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` until the stop completes (§11.10). A late `OK` before then is the final result. The dedup record stays `IN_FLIGHT` until then, so no duplicate can start while the handler may still be running.

### 13.5 First-wins and attempt currency

The **current attempt** of a call/branch is the one whose number equals `current_attempt` (most recently assigned by first dispatch, a retry schedule, or a redelivery, §11.7). `complete(attempt_ref, result, next)` applies these rules atomically:

| Result | From current attempt | From a non-current attempt |
|---|---|---|
| `OK`, non-retryable `APP_ERROR` | wins if the call/branch has no final result (→ final) | wins if no final result yet (→ final; the current attempt, if running, is sent a cancel and reported `GONE` on its next heartbeat; its group slot is released at completion, so `group_max_in_flight` may be briefly exceeded by at most one attempt for up to one heartbeat interval [SD, accepted]) |
| retryable `APP_ERROR`, `Failed` | attempt outcome → §13.3 via `next` (or pending outcome becomes final if the attempt is stopping) | recorded on that attempt only; no effect on the call/branch |
| `Cancelled` (cancel ack) | if the attempt is stopping → pending outcome becomes final; otherwise treated as `RESPONDER_FAILED/UNREQUESTED_CANCEL` → §13.3 | recorded on that attempt only |

"Pending outcome becomes final" is always governed by the completion rule of §11.10 step 5: after **any** attempt ends (current or non-current), if the call/branch has a pending outcome and no live attempt remains, the pending outcome becomes final. Apart from that rule, lease expiry, cancel ack, failure or `StopGrace` expiry of a **non-current** attempt end only that attempt (no retry decision, no redelivery).

Once a call/branch has a final result, later completions return `Completion::AlreadyCompleted` (SDK gets `ResultAck{accepted:false}` and discards) — **except an exact replay** of the completion that was accepted (same attempt ref and same result hash), which returns `Accepted` again (idempotency, §19.1 rule 3).

### 13.6 Redelivery (AT_LEAST_ONCE)

- Trigger: the `ATTEMPT_LEASE` reaper claims an expired attempt lease of an `AT_LEAST_ONCE` call/branch.
- Applies only to the **current** attempt (a non-current attempt's lease expiry ends only that attempt, §13.5).
- If `redeliveries < max_redeliveries` and `now < deadline`: the attempt ends `RESPONDER_LOST`, a new attempt is enqueued **immediately** (no backoff) **in the same group** with queue expiry = **the call deadline** (`Next::Redeliver{queue_expires_at: deadline}`), so it waits in the backend for a replacement responder of that group for as long as the deadline allows (L28, L30); `redeliveries += 1`. The invocation carries the same idempotency key and the new attempt number.
- Otherwise: fall through to retry evaluation (§13.3 step 3) with `o = RESPONDER_LOST`.
- Redeliveries count toward neither `max_attempts` nor quotas; they do count in `attempts` reported in the outcome.
- Accepted caveat: redelivery can execute the handler more than once; handlers of `AT_LEAST_ONCE` ops MUST be idempotent using the idempotency key and attempt number passed to them.

---

## 14. Idempotency & deduplication

### 14.1 When dedup applies

An op is **idempotent** iff `idempotency.source` is set. Dedup applies only to `REQUEST_RESPONSE` ops (registry-enforced) and only when a key is present for the call. `AT_LEAST_ONCE` requires idempotency.

### 14.2 Key extraction

- **`key_field`**: the key is read from the decoded request at the dotted path. `string`/`bytes` MUST be non-empty; integer fields: if declared `optional`, presence is required; otherwise any value (including 0) is accepted [SD]. Missing/empty → `REJECTED/INVALID_ARGUMENT`. Canonical string form: strings as-is (UTF-8), bytes as base64url without padding, integers in decimal. A caller-supplied out-of-band key is ignored (warning logged at DEBUG). The generated stub refuses to send a request whose key field is missing/empty (client-side check, §30.6).
- **`key_header`**: the key comes from the call header (`idempotency_key` in gRPC `CallHeader`; `Idempotency-Key` HTTP header). For `AT_LEAST_ONCE` ops the key is REQUIRED (`REJECTED/INVALID_ARGUMENT` if missing) — the SDKs auto-generate a random key (UUIDv4) per logical call when the application doesn't supply one, and reuse it on SDK-level resubmissions. For `AT_MOST_ONCE` ops the key is optional (no key ⇒ no dedup).
- Key constraints: 1–256 bytes after canonicalization, printable [SD].

### 14.3 Scope

The dedup scope is a string computed by the CEL expression `idempotency.scope`. Its environment contains **identity variables only** (`client`, `user`, `tenant`, `op`) — never `request` — so that the same scope can be recomputed for a caller that attaches or cancels without a request (registry rule `SCOPE_IDENTITY_ONLY`). Default [SD]:

```cel
has(user.subject) ? "user:" + user.issuer + "|" + user.subject
  : (tenant != "" ? "tenant:" + tenant
  : (client.id != "" ? "client:" + client.id : ""))
```

(`user.issuer` is an automatic attribute set to the validated `iss`, §25.3, so equal `sub` values from different IdPs never share a scope.)

The default puts each end user in their own scope (so users of the same tenant cannot see, attach to or cancel each other's calls), falls back to the tenant for service-to-service calls, then to the client. Examples of explicit scopes: `"tenant"` (whole tenant shares keys), `"client.id"`. An empty scope result means **anonymous**: for idempotent ops → `REJECTED/INVALID_ARGUMENT`; attach and cancel by anonymous callers → `REJECTED/PERMISSION_DENIED`. The scope is stored in every call record (for non-idempotent ops computed with the default expression) and used by attach/cancel authorization (§17).

### 14.4 Dedup record

Backend record keyed by `(op_id, sha256(scope), sha256(key))`:

| Field | Description |
|---|---|
| `call_id` | the call that owns the key |
| `request_hash` | `sha256` over the **deterministic protobuf encoding** of the validated request (fields ordered by number, map entries ordered by key, unknown fields appended in received order). JSON requests are transcoded to protobuf first, so equivalent gRPC and HTTP requests hash identically. |
| `state` | `IN_FLIGHT` or `COMPLETED` |
| `cached` | whether the final result/error is retained |
| `admitted_at`, `expires_at` | `IN_FLIGHT` records do not expire by time; instead they are treated as **absent** when the referenced call record no longer exists (lost, e.g. in a Redis failover) — checked inside `admit` and by the sweeper. On completion `expires_at = max(admitted_at + window, completed_at)` |

### 14.5 Admission behaviour (inside `admit`)

| Existing record (not expired) | Request hash | Result |
|---|---|---|
| none | — | create `IN_FLIGHT` → new call (`Admitted`) |
| `IN_FLIGHT` | equal | `Attached{call_id}` — the caller becomes an attachment of the running call, with its own deadline (§11.9) |
| `IN_FLIGHT` or `COMPLETED` | different | `Conflict` → `IDEMPOTENCY_CONFLICT` (with the existing `call_id`) |
| `COMPLETED`, `cached` | equal | `Attached{call_id}` → the stored final outcome/result is returned immediately |
| `COMPLETED`, not cached | equal | `Attached{call_id}` → `RESULT_EXPIRED` (detail_code = original final code) |

Rate quotas are consumed by every admission including attaches; the concurrency quota is checked and a slot taken only when a new call is created — i.e. `admit` evaluates rate quotas, then the dedup lookup, then (only for a new call) concurrency quotas, then creates the dedup record — so a resubmission or duplicate of a running call is never `THROTTLED` by concurrency [SD; consistent with L107: quotas are still checked before the dedup **claim**]. Attached callers' traces get a span link to the original call's trace (§28.1).

### 14.6 Record lifecycle by final outcome

| Final outcome | Dedup record |
|---|---|
| `OK`, non-retryable `APP_ERROR` | → `COMPLETED`; result cached if its encoded size ≤ `max_cached_result_bytes`, else `cached=false` |
| `INCOMPLETE` (broadcast) | → `COMPLETED`; the full set of branch results cached if total size ≤ limit |
| retryable `APP_ERROR`, `NO_RESPONDERS`, `OVERLOADED`, `RESPONDER_LOST`, `RESPONDER_FAILED`, `UNAVAILABLE`, `INTERNAL` | **released** (deleted) so a later request with the same key executes |
| `DEADLINE_EXCEEDED`, `CANCELLED` | stays `IN_FLIGHT` until the execution stops (responder result, cancel ack, or lease loss). A late `OK`/non-retryable `APP_ERROR` → `COMPLETED` and cached; otherwise released. |
| `REJECTED`, `THROTTLED` | no record was created |
| `IDEMPOTENCY_CONFLICT`, `RESULT_EXPIRED` | existing record unchanged |

While a call is retrying (`BACKOFF`), its record stays `IN_FLIGHT`; release happens only on the final outcome.

### 14.7 Retention

The stored result of an idempotent call is kept until `max(completed_at + result_retention, dedup expires_at)`; for non-idempotent calls until `completed_at + result_retention`. Payloads are encrypted if `encrypt_payloads` (§27).

### 14.8 Window validation

Registry rejects `window < timeout` (`DEDUP_WINDOW_LT_TIMEOUT`).

### 14.9 Caveat

Dedup prevents duplicate **calls** from reaching handlers; it cannot prevent duplicate **executions** caused by `AT_LEAST_ONCE` redelivery or retries of `RESPONDER_LOST`/`RESPONDER_FAILED`/`ATTEMPT_TIMEOUT`. Handlers receive `idempotency_key` and `attempt` to dedup their own side effects.

---

## 15. Broadcast

### 15.1 Eligibility

`dispatch: BROADCAST` only on `REQUEST_RESPONSE` ops. Callers cannot choose dispatch.

### 15.2 Membership snapshot

At dispatch, after the optional wait (§11.5: node-driven for AT_MOST_ONCE, backend-driven for AT_LEAST_ONCE), the node (or reaper) reads `members(op)` and takes the set of groups with ≥1 live registration. One **branch** per group is created in the call record and one invocation per branch is enqueued (single atomic `dispatch(Target::Broadcast(groups))`). Groups that register later are not included. Zero groups after waiting → `NO_RESPONDERS`.

### 15.3 Branch execution

Each branch behaves like a unicast call pinned to its group: own attempts, leases, retries (§13), redelivery (ALO), attempt timeouts, queue expiry (`OVERLOADED`/`NO_RESPONDERS` for that branch). Branch failures never retry other branches.

### 15.4 Collect policies

| Policy | Call done when | Call outcome |
|---|---|---|
| `ALL` (default) | every branch is terminal, or the deadline passes | `OK` iff every branch is `OK`; else `INCOMPLETE` [SD interpretation] |
| `FIRST_OK` | first branch `OK` → remaining branches are **cancelled** (reason `COLLECT_SATISFIED`: queued branches removed with outcome `CANCELLED/COLLECT_SATISFIED`, executed `NO`; running branches become stopping, §11.10); or all terminal; or deadline | `OK` iff some branch `OK`; else `INCOMPLETE` |
| `QUORUM(n)` | `n` branches `OK` → remaining cancelled; or impossible to reach `n` (OK + non-terminal < n) [SD early exit] → remaining cancelled; or deadline | `OK` iff ≥ n `OK`; else `INCOMPLETE` |

**At the call deadline**, every non-terminal branch gets pending outcome `DEADLINE_EXCEEDED` (queued branches terminal immediately; running ones stopping), and the call-level outcome is decided right then: `OK` if the policy is already satisfied, else `INCOMPLETE`, with all branch outcomes so far. Callers of a broadcast never receive a bare `DEADLINE_EXCEEDED` (L54).

Cancellation of remaining branches is cooperative (§17): responders may ignore it. The call-level outcome is **decided** (and delivered to attachments as `Final`) as soon as the "done when" condition holds; the call record becomes `COMPLETED` — and the dedup record is updated/cached — once every branch is terminal (§11.10; optionally bounded by `stop_grace`, §11.11). Results of branches that finish after the outcome was decided are recorded on the branch (visible in the UI) but do not change the decided outcome. The record stores `decided_outcome` (code + branch snapshot) as soon as it is decided; from then on the call is treated as **finished** for cancel (no-op returning the decided outcome), attach/`GetCall` (immediate `Final` with the decided outcome; `CallStatus.state = COMPLETED`) and dedup duplicates (receive the decided outcome), even though cleanup (stopping branches, dedup caching) completes later. Collect evaluation is a counting rule (`ok_count`, `terminal_count`, `branch_count`, `policy`, `quorum`) whose parameters the core stores on the call at dispatch; the backend applies it mechanically.

At the call deadline, non-terminal branches get `DEADLINE_EXCEEDED` and cancel requests (§11.9 applies per branch).

### 15.5 Delivery to callers

- gRPC: the caller receives one `BranchResult{group, outcome, payload}` frame per branch as it becomes terminal (while the call is not done), then a `Final` frame with the call-level outcome and **all** branch outcomes. SDKs expose a stream of branch results and `collect()` (§30.5).
- HTTP: SSE (`event: branch` per branch, `event: final`) or, with `Accept: application/json`, one JSON document with the call outcome and the branch array (§24.4).

### 15.6 Dedup

The dedup record covers the whole broadcast. When the decided outcome is `OK` or `INCOMPLETE`, on completion it caches the **decided snapshot** — the call-level outcome and branch outcomes/results exactly as delivered to the original caller in `Final` (size limit applies to the sum); branch results that arrive after the decision are visible in the UI only. A duplicate receives the same set as the original caller. A broadcast whose decided outcome is `CANCELLED` (§17.3 step 5) releases the dedup record when it completes — even if some branch later returns `OK` (the decided outcome is fixed, §15.4; unlike unicast cancels, no late result is cached).

---

## 16. Streaming

### 16.1 Scope

`REQUEST_STREAM`, `STREAM_REQUEST`, `CHANNEL`. Always `UNICAST`, `AT_MOST_ONCE`; no retries, no dedup, no broadcast, no re-attach.

### 16.2 Channels

Each streaming call has up to two backend **stream channels** keyed by call_id:
- `up`: caller → responder items (`STREAM_REQUEST`, `CHANNEL`); the initial `CallHeader` payload, if any, is item seq 1 for stream-request patterns [SD: the first frame MAY carry no payload].
- `down`: responder → caller items (`REQUEST_STREAM`, `CHANNEL`).

Channels are ordered, bounded logs (Redis: one Redis Stream key per direction, §21). They are **not** pub/sub.

### 16.3 Sequence numbers

Items carry `seq` starting at 1, contiguous per direction. The writer node appends with the next seq; `append` is idempotent for an identical `(seq, payload_hash)` and fails with `SeqConflict` otherwise. A reader that observes a gap (e.g. trimmed or lost entry) terminates the stream with `STREAM_INTERRUPTED` (detail_code `SEQ_GAP`).

### 16.4 Credit-based flow control

- Each channel has a cumulative **grant**: `granted_seq` (highest seq the receiver accepts) and `granted_bytes` (cumulative bytes accepted). Initial grant = `window_items` items / `window_bytes` bytes.
- The receiver (SDK) grants credits as its application consumes items (`Credits{n}` frames); the receiving node converts them into cumulative grants via `backend.grant(stream, granted_seq, granted_bytes)`.
- The sending node only appends when `seq ≤ granted_seq` and `cum_bytes + len ≤ granted_bytes`; otherwise it withholds credits from its local sender (the SDK's send call awaits). `append` enforces the grant atomically (`NoCredit` error).
- **How the sending node learns about grants**: `grant` publishes `StreamActivity` on `Call(call_id)`; in addition, while the sender is blocked (or holds fewer credits than its client could use) its node polls `stream_state(stream)` (§19.3) every 200 ms [SD]. The node forwards new credits to its own client (`Credits` frame to callers, `SessionCredits` to responders) as `granted − sent`.
- The `END` (half-close) marker never requires credit, so half-close cannot deadlock.
- End-to-end effect: a slow consumer stops a fast producer; backend memory per stream is bounded by the window.
- For the HTTP SSE edge the node grants credits only as fast as the HTTP connection drains (TCP backpressure).

### 16.5 Timeouts

- `timeout`: maximum total duration (may be hours; capped by `caps.max_timeout`).
- `idle_timeout`: if no item is appended in either direction for `idle_timeout`, the `STREAM_IDLE` reaper ends the stream with `DEADLINE_EXCEEDED` (detail_code `IDLE_TIMEOUT`) and cancels the responder.

### 16.6 Limits and validation

`max_item_bytes` per item (`REJECTED/PAYLOAD_TOO_LARGE` for caller items; `RESPONDER_FAILED/PAYLOAD_TOO_LARGE` for responder items) and optional `max_items` per direction (exceeding ends the stream with the same outcomes, detail_code `MAX_ITEMS`). If `validate_items` (default true) every item is decoded and validated by the node receiving it from the client before `append`; failures end the stream (`REJECTED/INVALID_ARGUMENT` for caller items, `RESPONDER_FAILED/INVALID_RESPONSE` for responder items).

### 16.7 Termination

- **Half-close**: either side may close its sending direction (`HalfClose` frame) → an `END` marker is appended to its channel. For `STREAM_REQUEST`, after the caller half-closes, the responder returns the single response (or error). For `CHANNEL`, each direction closes independently; the call ends when the responder completes with a final outcome.
- **Final outcome**: the responder's completion (`OK`, `APP_ERROR`, `RESPONDER_FAILED`), cancel, deadline, idle timeout, or interruption. Delivered items stay delivered; the final frame follows the last item.
- **Cancellation**: caller `Cancel` frame or explicit cancel (§17) → propagated to the responder (cooperative); the caller gets `CANCELLED` immediately.
- **Caller disconnect** (Invoke stream closed by the client without `Cancel`): per L67 this is a **detach**, not a cancel. Since streams cannot be re-attached, nobody grants further credits for `down` items, so the responder's sends block and the stream ends at `idle_timeout` (→ `DEADLINE_EXCEEDED/IDLE_TIMEOUT`, responder cancelled) or at the call deadline. Treating stream disconnects as an immediate cancel would free resources sooner; it is listed as an open item (§33.2) because it deviates from L67.
- **Interruption**: if the node serving the caller's stream or the responder's Session dies or drains, or the Session carrying the stream drops, the stream ends `STREAM_INTERRUPTED` for the surviving side. Detection: immediate when the node observes the drop locally; otherwise via the `NODE_LEASE` reaper (§22.2), which interrupts all streaming calls whose `caller_node` or attempt `node_id` is the dead node. A responder that reconnects after a Session drop does not resume streams; its SDK aborts their handlers' I/O (the handler sees a cancelled context).

### 16.8 Retention

Items are trimmed once read past (`read(from_seq)` allows trimming `< from_seq`); channels are deleted at call completion + 1 min [SD].

---

## 17. Cancellation, detach, attach

### 17.1 Entry points

| Surface | Form |
|---|---|
| gRPC, in-stream | `Cancel{reason}` client frame on the call's own `Invoke`/`Attach` stream |
| gRPC, standalone | `Gateway.Cancel(CancelRequest{selector, reason})` |
| HTTP | `POST /v1/calls/{call_id}:cancel` (body `{reason}`), `POST /v1/ops/{op}:cancel` (body `{idempotency_key, reason}`) |
| Control plane | `POST /api/v1/calls/{id}:cancel`, bulk `POST /api/v1/calls:cancel` with filter `{op?, client_id?, tenant?, state?}` |
| SDK | `CallHandle.cancel(reason)`, `client.cancel(call_id, reason)`, `client.cancelByKey(op, key, reason)` |

`CallSelector = CallId(call_id) | IdempotencyKey(op, key)`; for the key form the scope is computed from the requesting caller's identity (so a caller can only target keys in its own scope). Consequently cancel-by-key needs the identity that defines the scope (e.g. a valid user token for the default user-based scope); the creating-client rule (§17.2) applies only to `CallId` selectors. SDKs therefore keep the `call_id` from `Accepted` and prefer it; cancel-by-key is the fallback for callers that never received `Accepted` [SD limitation].

### 17.2 Authorization

`authz.cancel` CEL (environment §25.6 with variables `call` = target call summary incl. `scope`, `tenant`, `client_id`; `caller` = requesting identity incl. its computed `scope`). Default [SD]:

```cel
(caller.client.id != "" && caller.client.id == call.client_id) || (caller.scope != "" && caller.scope == call.scope)
```

i.e. the same workload that created the call (no user token needed — important for long calls whose user token has expired), or a party in the same scope. Control-plane users with role `operator` or `admin` can always cancel.

### 17.3 Semantics

1. **Idempotent**: cancelling a terminal call is a no-op returning its final outcome.
2. **Before any claim** (`WAITING`, `QUEUED`, `BACKOFF` with no attempt ever claimed): the queued invocation is removed atomically; the call becomes `COMPLETED(CANCELLED, executed NO)` — guaranteed nothing ran (or will run).
3. **Running**: `cancel = {requested_at, reason, by}` is set on the record and the running attempt becomes **stopping** (§11.10) with pending outcome `CANCELLED`. All attachments are immediately answered `CANCELLED` (executed UNKNOWN) and stop waiting. The responder is notified:
   - **fast path**: a notification to the node holding the attempt's session (`attempts[].node_id`), which sends `CancelInvocation{attempt_ref, reason}` on the Session;
   - **guaranteed path**: every heartbeat ack carries the attempt's state, including `cancel_requested`, so a responder that moved to another node learns within one heartbeat interval.
   Cancellation is cooperative: the handler sees `ctx.cancelled()`; it may stop (SDK reports `CANCELLED` → record `CANCELLED`, executed UNKNOWN) or ignore it and finish (a late `OK`/declared error is recorded as the final outcome and cached for dedup, §14.6).
4. **In BACKOFF after earlier attempts**: like (2), with `executed` computed per §12.5 from the earlier attempts.
5. Broadcast: queued/waiting/backoff branches become terminal `CANCELLED` (executed per §12.5); running branches become stopping with pending outcome `CANCELLED`; the call-level outcome is decided as `CANCELLED` (`decided_outcome`, with the branch snapshot) [SD — L54 names only `OK`/`INCOMPLETE` as broadcast call outcomes; `CANCELLED` for an explicitly cancelled broadcast is listed in §33.2].
6. Streams: §16.7.
7. `reason` (≤ 256 chars) is passed to the responder in `CancelInvocation`, recorded in the call record, the audit log (§28.4) and the call span as an event.
8. Dedup: the record stays `IN_FLIGHT` until the responder stops (§14.6).

### 17.4 Detach and re-attach

- **Detach**: `Detach` frame, or the client closing its `Invoke`/`Attach` stream. Only that party stops waiting; nothing changes in the backend; no cancel. (For streaming calls the stream then ends by idle timeout, §16.7.)
- **Attach**: `Gateway.Attach(AttachHeader{call_id})` / HTTP `GET /v1/calls/{call_id}` and `…/events` / `GetCall`. Allowed only for `REQUEST_RESPONSE` calls. Authorization [SD]: a fixed rule (independent of `authz.cancel`): `(caller.client.id != "" && caller.client.id == call.client_id) || (caller.scope != "" && caller.scope == call.scope)`. An `on_behalf_of` token is optional for attach/get/cancel; if supplied it must be valid (else `REJECTED/UNAUTHENTICATED`). SDKs re-attach with the client token only, so expired user tokens never block re-attach of long calls. Control-plane users can view calls via the Admin API instead. The attachment gets its own deadline (`timeout` from the attach header, tightened to the op's policy timeout). It receives: progress frames, then the final outcome when available. If the call is already terminal and its result retained → immediate final; result not retained → `RESULT_EXPIRED`; record gone → `REJECTED/NOT_FOUND`.
- **Transparent SDK re-attach**: if a caller's connection to a node breaks while a request-response call is pending (and the call_id is known from `Accepted`), the SDK reconnects (any node) and attaches with the same call_id and the **remaining** time to its original deadline (§30.4). If the connection broke before `Accepted` arrived, the SDK resubmits the call: with an idempotency key (field or auto-generated header key) the resubmission attaches via dedup; without a key, the SDK reports `UNAVAILABLE`-class transport failure to the application (no blind resubmit) [SD].

---

## 18. Responders: sessions, registrations, leases, capacity, progress

### 18.1 Session lifecycle

1. The responder SDK opens `Gateway.Session` (bidi) with `authorization: Bearer <client access token>` metadata.
2. Client → `Hello{sdk, sdk_version, protocol, capabilities[], instance_labels, resume?}`; node → `Welcome{session_id, node_id, capabilities[], lease_ttl, heartbeat_interval, token_expires_at, sdk_status}`. Capability negotiation per §30.9.
3. Client → `Register{reg_ref, group, ops[], capacity, descriptor_set, descriptor_hash}`; all ops of one registration MUST belong to **one contract** (the descriptor set and hash are that contract's) [SD]; a process registers several times for several contracts or groups. Node → `Registered{reg_ref, reg_id}` or `RegisterFailed{reg_ref, reason, violations[]}`.
4. Client → `GrantInvocations{reg_id, n}` (additive); the node claims invocations while local credits > 0 (§18.5).
5. Node → `Invocation{…}` (§23.4); client → `Result{attempt_ref, …}`; node → `ResultAck{attempt_ref, accepted}`.
6. Every `heartbeat_interval`: client → `Heartbeat{in_flight[] {attempt_ref, progress?}}`; node → `HeartbeatAck{registrations[] state, attempts[] state}` where attempt state ∈ `RUNNING` (live, not stopping — current or not), `CANCEL_REQUESTED{reason}` (the attempt is **stopping**, for any reason: cancel, deadline, attempt/progress timeout, collect satisfied), `GONE` (the attempt has ended: its result was accepted or another attempt won, its lease expired, `StopGrace` expired, or the call is terminal).
7. Before token expiry: client → `ReAuth{access_token}`; node validates (incl. client registry check) → `ReAuthOk{expires_at}` or closes the Session with `UNAUTHENTICATED`. Tokens not renewed by expiry → Session closed (attempts keep running until their lease ends; the SDK reconnects with a fresh token and resumes).
8. Node → `GoAway{reason, reconnect_after}` (drain); the SDK reconnects elsewhere and resumes.
9. Graceful SDK shutdown: client → `Drain` (stop credits), wait for in-flight handlers up to the responder's `drain_timeout`, then `Deregister` all and close. Handlers still running at drain timeout are cancelled and reported `RESPONDER_FAILED/DRAIN_TIMEOUT`.

### 18.2 Resume after reconnect

When a Session drops (node death, network, GoAway), the SDK reconnects to any node with `Hello.resume{previous_session_id, registrations[reg_id + definition], in_flight[attempt_ref]}`. The node:
- re-binds each registration to the new session (`register` with the same `reg_id` is idempotent; the registration's `node_id`/`session_id` are updated);
- calls `progress()` for the in-flight attempts with the new `session_id`/`node_id`, so fast-path cancel notifications reach the new node; attempts whose state is `GONE` are reported so the SDK can stop sending results for them;
- streaming attempts are not resumed (§16.7): the SDK aborts them locally.
Results for in-flight unary attempts are sent on the new Session as usual.

### 18.3 Registrations and leases

- A registration = `(session_id, group, ops[], capacity, labels)`; `reg_id` [SD: `r_` + UUIDv7] chosen by the node on first registration and reused on resume.
- Each op must pass `authz.serve` (CEL with `group` and `op` variables). Failure → `RegisterFailed{PERMISSION_DENIED}` for the whole registration [SD].
- The registration lease (`lease_ttl`) is renewed by heartbeats (`renew`). A dropped connection does **not** remove registrations; they expire after the lease unless resumed. Expired registrations stop being returned by `members()` (lazy) and are swept.
- Each claimed attempt has its own **attempt lease** (`lease_ttl`) renewed by heartbeats listing the attempt (`progress`). Expiry ⇒ `RESPONDER_LOST` (§12) via the `ATTEMPT_LEASE` reaper.

### 18.4 Responder settings (narrow only)

Set in the SDK at `serve()` time (§30.7): `group`, which ops of a service to register (subset allowed), `capacity` (≤ `caps.max_capacity_per_session`), `drain_timeout` (SDK-local), `instance labels` (e.g. `version`, `zone`, `pod`; ≤ 16 labels, ≤ 256 B each [SD]). Validated at registration; they can only narrow what Ostrel sends (never change contract semantics). Labels are shown in the UI and stored on attempts; they are reserved for future zone-aware routing.

### 18.5 Capacity and credits (pull model)

- The SDK grants credits per registration up to `capacity − in_flight`; the node keeps a local credit counter per registration and calls `claim_invocations(reg_id, credits)` whenever (a) credits become available, (b) a dispatch notification for one of the registration's `(op, group)` queues (or the op's unassigned queue) arrives, (c) every `poll_interval` while credits > 0.
- `claim_invocations` atomically pops eligible invocations across the registration's queues (fair rotation across ops [SD]), respecting `group_max_in_flight`, `avoid_session`, and queue expiry, and creates attempt assignments with leases. Busy responders simply do not claim, so load follows free capacity.
- Advertised credits are reported in `renew` and returned by `members()` for group selection and `OVERLOADED` decisions (approximate by design).

### 18.6 Results

`Result{attempt_ref, oneof{ payload | app_error | failure{detail, detail_code} | cancelled }}`. The node validates (§9.12, §12.4), encrypts if needed (§27), calls `complete()`, and replies `ResultAck{accepted}`. If the node cannot reach the backend, it replies `ResultAck{accepted: false, retry: true}` and the SDK retries delivery (possibly via another node) until the attempt state is `GONE` or acknowledged.

### 18.7 Progress and `progress_interval`

- `ctx.progress(percent?: 0–100, message?: ≤ 256 chars)` records progress; the SDK sends it **immediately** as an out-of-cycle `Heartbeat` frame carrying only that attempt, coalesced to at most one per second per attempt [SD]. `Invocation` carries the attempt's `progress_interval` and `attempt_deadline` so the SDK knows the constraints.
- The backend stores the last progress on the call record; callers receive `Progress` frames (gRPC) / `event: progress` (SSE), at most once per second per call [SD]; the UI shows it.
- If `progress_interval` is set, each attempt has a `PROGRESS` expiry at `last_progress_at (or claimed_at) + progress_interval`. Automatic SDK heartbeats do **not** count as progress. On expiry: the attempt becomes **stopping** (§11.10) with outcome `RESPONDER_FAILED/PROGRESS_TIMEOUT` (executed UNKNOWN), and §13.3 applies (retry only for ALO with `RESPONDER_FAILED ∈ retry_on`, via `Next::StopAndRetryAt`; otherwise `Next::Stop` and the pending outcome becomes final when the stop completes).

---

## 19. Backend abstraction

### 19.1 Design rules (normative)

1. **Semantic, atomic operations.** Each trait method performs one atomic state transition of Ostrel's state machines (call, attempt, registration, stream, dedup, quota). Backends implement them natively (Redis Lua scripts; a future Postgres adapter would use SQL transactions). There are no generic get/set/CAS primitives in the trait.
2. **The core owns policy; the backend owns state.** Backends never evaluate CEL, never decide retries, never compute timeouts or backoff. When a transition depends on policy, the core computes the decision and passes it in (e.g. `Next::RetryAt(ts)`), and the backend applies it only if its preconditions still hold (optimistic concurrency on attempt identity).
3. **Idempotent where retried.** Methods that nodes may retry after a timeout MUST be idempotent: repeating the same request yields the same result and no extra effect. This covers `admit` (by `call_id`: a replay returns the original `Admitted`/`Attached`/`Conflict`; a `Throttled` result changed nothing and is simply re-evaluated), `register` (by `reg_id`), `complete` (an exact replay — same attempt ref and result hash — returns the original `Completion`), `resolve` (stale-checked), `dispatch` (precondition-checked), `claim_invocations` (by `claim_id`: a replay within 60 s [SD] returns the same invocations), `append` (by seq + payload hash), `grant` (monotonic), `cancel`, `progress`, `put_revision`, `ack_expired`.
4. **Backend time.** Every comparison against `expires_at`, deadlines, leases or quota windows happens inside the backend using its own clock. `now()` exposes that clock to nodes.
5. **Lazy expiry for correctness.** Every read treats records whose `expires_at ≤ now` as absent. Deletion (sweeping, native TTL) is only an optimization.
6. **Active expiry via claimable expiry index.** Anything that must *cause an action* when it expires is placed in an expiry index and handled by reapers through `claim_expired` (§19.4).
7. **Notifications are hints.** Backends publish notifications on state changes; consumers MUST converge via polling if notifications are lost or unsupported.
8. **Capabilities degrade gracefully, never change semantics.**
9. **The conformance suite is the contract** (§19.6). A backend is correct iff it passes the suite.

### 19.2 Capabilities

```rust
pub struct Capabilities {
    pub native_expiry: bool,      // passive cleanup happens automatically (sweep may be infrequent)
    pub notifications: bool,      // subscribe/notify supported; else nodes poll
    pub durable: bool,            // survives process restart (memory: false)
    pub multi_node: bool,         // safe with >1 node (memory: false)
    pub max_value_bytes: u64,     // largest single stored payload
}
```

### 19.3 The trait (normative signatures; Rust)

```rust
pub type Ts = i64;                       // backend time, unix epoch microseconds
pub type Seq = u64;                      // global contracts change sequence

#[async_trait::async_trait]
pub trait Backend: Send + Sync + 'static {
    // ── meta ──────────────────────────────────────────────────────────────
    fn capabilities(&self) -> &Capabilities;
    async fn now(&self) -> Result<Ts>;
    async fn layout_version(&self) -> Result<Option<u32>>;
    async fn migrate(&self, to: u32) -> Result<()>;                  // idempotent

    // ── contracts (§9) ────────────────────────────────────────────────────
    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision>;
        // PutRevision::Written{seq, revision} | Unchanged{revision} | SeqMismatch{current}
    async fn delete_contract(&self, package: &str, expect_seq: Seq) -> Result<PutRevision>;
    async fn contracts(&self, since: Seq) -> Result<ContractChanges>;   // latest revisions changed after `since`
    async fn revision(&self, package: &str, rev: u32) -> Result<Option<Revision>>;
    async fn revisions(&self, package: &str) -> Result<Vec<RevisionMeta>>;

    // ── nodes ─────────────────────────────────────────────────────────────
    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()>;  // upsert + NODE_LEASE expiry
    async fn node_leave(&self, node_id: &NodeId) -> Result<()>;
    async fn nodes(&self) -> Result<Vec<NodeInfo>>;

    // ── membership (§18) ──────────────────────────────────────────────────
    async fn register(&self, r: Registration) -> Result<RegId>;       // idempotent by r.reg_id; re-binds session/node
    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>>;
        // RegRenewal{reg_id, advertised_credits}; LeaseState::Ok{expires_at} | Gone
    async fn deregister(&self, reg_id: &RegId) -> Result<()>;
    async fn members(&self, op: &OpId) -> Result<Vec<GroupInfo>>;    // GroupInfo{group, live_registrations, advertised_credits}
    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>>;

    // ── call state machine (§11–§17) ──────────────────────────────────────
    async fn admit(&self, c: NewCall) -> Result<Admission>;
        // atomic: EXACT quotas → dedup claim → call record (ADMITTED) → CallDeadline + Dispatch expiry entries
        // idempotent by c.call_id (a replay returns the original Admitted/Attached/Conflict; Throttled is re-evaluated)
        // Admission::Admitted{call_id} | Attached{call_id, record_state} | Conflict{call_id}
        //          | Throttled{quota, retry_after}
    async fn wait(&self, call: &CallId, until: Ts, recheck_at: Option<Ts>) -> Result<Transition>;
        // ADMITTED → WAITING, or WAITING → WAITING (re-schedule, stale-checked);
        // Wait expiry at recheck_at.unwrap_or(until); removes Dispatch entry
    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition>;
        // per-branch precondition: call not terminal/cancelled and target branch(es) ∈ {ADMITTED, WAITING, BACKOFF}
        // (the call itself may be RUNNING when retrying one broadcast branch). → QUEUED.
        // DispatchSpec{target, attempt, queue_expires_at, avoid_session, collect: Option<CollectRule>}
        // Target::Group{branch, group} | Unassigned | Broadcast{groups}
        // from BACKOFF the spec's attempt MUST equal the branch's current_attempt (already advanced by
        // RetryAt/StopAndRetryAt); otherwise sets current_attempt = attempt.
        // enqueues invocation(s), Queue expiry entries; removes Dispatch/Wait/RetryDue
        // entries; notifies queue channels
    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Vec<Invocation>>;
        // ClaimRequest{claim_id, reg_id, session_id, node_id, max: u32, lease_ttl}
        // pops eligible queued invocations of the registration's (op, group) queues and the ops' unassigned
        // queues (respecting an invocation's allowed_groups). An invocation is claimable only if its
        // call/branch is non-terminal, not cancelled, its attempt == the branch's current_attempt, and its
        // queue expiry has not passed; stale invocations are deleted. Honours group_max_in_flight using the
        // limit for the claimer's group read from the candidate call's `group_limits` field (written at
        // admission from the PolicySnapshot), and avoid_session. → RUNNING; creates attempt assignment, adds the
        // attempt to the group in-flight set, AttemptLease (+ AttemptTimeout, Progress) expiry entries.
        // Idempotent by claim_id (replay returns the same invocations).
    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion>;
        // responder-produced result; rules of §13.5 (first-wins, attempt currency, stopping).
        // `next` = core-computed continuation if this result is a non-final current-attempt outcome:
        // Next::Final | RetryAt(Ts). Completion::Accepted{final: bool} | AlreadyCompleted | Gone
        // Every attempt-ending effect removes the attempt from the group in-flight set and its expiry entries.
    async fn resolve(&self, r: Resolve) -> Result<Transition>;
        // node/reaper-produced outcomes, each with core-computed Next:
        // Resolve::{AttemptLost, AttemptTimedOut, ProgressMissed, QueueExpired, WaitExpired, Deadline,
        //           StopGraceExpired, CollectSatisfied, StreamInterrupted, StreamIdle, Fail{outcome}}
        //   + target (attempt ref or call/branch)
        //   + Next::{Final, RetryAt, Redeliver{queue_expires_at}, Stop{pending_outcome}, StopAndRetryAt}
        // Next::Stop / StopAndRetryAt put a running attempt into stopping (§11.10); a StopGrace entry is added
        // if the call's stored stop_grace is set. Ends of non-current attempts never trigger a retry decision or
        // redelivery; after ANY attempt end, if the branch has a pending outcome and no live attempt remains,
        // the pending outcome becomes final (§11.10 step 5).
        // preconditions checked against the attempt/branch identity; stale → Transition::Stale
    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>>;
        // renews attempt leases, records progress, re-homes session/node; returns RUNNING|CANCEL_REQUESTED{reason}|GONE
    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult>;
        // CancelRequest{reason, by}. No live attempt → queued invocations deleted, COMPLETED(CANCELLED,
        // executed per §12.5); live attempts → cancel flag, every running attempt marked stopping with
        // pending outcome CANCELLED (+StopGrace if the call's stop_grace is set), queued invocations deleted,
        // CancelAttempt notifications; terminal or decided (broadcast) → no-op returning the outcome
    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>>;
    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>>;
    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>>;
    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>>;

    // ── streams (§16) ─────────────────────────────────────────────────────
    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()>;
        // monotonic max; publishes StreamActivity on Call(call_id)
    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState>;
        // {granted_seq, granted_bytes, last_seq, cum_bytes, closed: bool, call_terminal: bool}
    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult>;
        // AppendResult::Ok | Duplicate | NoCredit | SeqConflict | Closed ; refreshes STREAM_IDLE expiry
    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>>;  // MAY trim < from_seq

    // ── expiry (§22) ──────────────────────────────────────────────────────
    async fn claim_expired(&self, kind: ExpiryKind, batch: u32, claim_ttl: Duration) -> Result<Vec<Expired>>;
        // returns entries with expires_at ≤ now, hiding them for claim_ttl (visibility timeout)
    async fn ack_expired(&self, kind: ExpiryKind, ids: &[ExpiryId]) -> Result<()>;   // remove without action
    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64>;

    // ── notifications (§22.4) ─────────────────────────────────────────────
    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream>;
    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()>;
    async fn notify(&self, channel: Channel, event: Event) -> Result<()>;

    // ── crypto & audit (§27, §28.4) ───────────────────────────────────────
    async fn put_dek(&self, dek: WrappedDek) -> Result<()>;                  // idempotent by dek_id
    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>>;
    async fn append_audit(&self, e: AuditEvent) -> Result<()>;
    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>>;
}
```

Relative to the method set sketched during design (capabilities, now, put_revision, contracts, node_heartbeat, register, renew, deregister, members, admit, dispatch, claim_invocations, complete, progress, cancel, call, append/read, claim_expired, sweep, subscribe/notify), this spec adds methods needed to make every transition semantic and atomic: `wait`, `resolve` (node/reaper outcomes), `grant` and `stream_state` (stream credits), `ack_expired`, read-only listing methods for the control plane, contract deletion/history, DEK and audit storage, layout/migrate. All follow §19.1.

Key types (abbreviated; full definitions in `ostrel-backend/src/types.rs`):

```rust
pub struct NewCall {
    pub call_id: CallId, pub op: OpId, pub record: CallRecordInit,   // everything in §11.7 known at admission
    pub deadline: Ts, pub dedup: Option<DedupSpec>, pub quotas: Vec<QuotaCheck>,
}
pub struct DedupSpec { pub scope_hash: [u8;32], pub key_hash: [u8;32], pub request_hash: [u8;32] }
pub enum QuotaCheck {
    Rate { name: String, key_hash: [u8;32], rate_per_second: f64, burst: u32 },
    Concurrency { name: String, key_hash: [u8;32], max_in_flight: u32 },   // slot held until call terminal
}
pub struct AttemptRef { pub call_id: CallId, pub branch: String, pub attempt: u32 }
pub enum AttemptResult {
    Ok { result: Bytes }, AppError { err: AppErrorBlob, retryable: bool },
    Failed { detail: String, detail_code: String }, Cancelled,
}
pub enum Next {
    Final,                                   // final for the branch — unless another attempt is still live, in
                                             // which case it becomes the pending outcome (§11.10 step 4a)
    RetryAt(Ts),                             // attempt ended; current_attempt += 1; retries += 1; BACKOFF; RetryDue
    Redeliver { queue_expires_at: Ts },      // attempt ended (lease lost); current_attempt += 1 and enqueued now,
                                             // same group; redeliveries += 1 (retries unchanged)
    Stop { pending_outcome: Outcome },       // attempt stays live but stopping; branch gets pending outcome
    StopAndRetryAt(Ts),                      // attempt stays live but stopping (non-current); current_attempt += 1;
                                             // retries += 1; BACKOFF; RetryDue at ts (attempt/progress timeout)
}
pub struct CollectRule { pub policy: CollectPolicy, pub quorum: u32 }   // stored on the call; applied as counting
pub struct Invocation {
    pub attempt_ref: AttemptRef, pub op: OpId, pub revision: u32, pub exchange_pattern: ExchangePattern,
    pub deadline: Ts, pub attempt: u32, pub idempotency_key: Option<String>, pub payload: Bytes /* maybe encrypted */,
    pub metadata: Vec<(String,String)>, pub forward: ForwardBlob, pub trace: TraceContext,
    pub lease_expires_at: Ts,
}
pub enum ExpiryKind {
    NodeLease, Dispatch, AttemptLease, AttemptTimeout, Progress, StopGrace,
    Queue, Wait, RetryDue, CallDeadline, StreamIdle,
}
pub enum SweepKind { Calls, Results, Dedup, Streams, Registrations, Nodes, Revisions, Deks, Audit, Quotas }
pub enum Channel { Contracts, Membership, Queue{op: OpId, group: String /* "*" = unassigned */}, Call(CallId), Node(NodeId) }
pub enum Event {
    ContractsChanged{seq: Seq}, MembershipChanged{op: OpId},
    Enqueued{op: OpId, group: String},
    CallChanged{call_id: CallId, state: CallState},          // terminal, progress, branch result, stream activity, cancel
    CancelAttempt{attempt: AttemptRef, reason: String},      // to the node holding the attempt's session
    StreamActivity{stream: StreamRef},
}
```

Transitions that change call state publish `CallChanged` on `Call(call_id)`; dispatch publishes `Enqueued` on `Queue{op, group}`; register/deregister/expiry publish `MembershipChanged`; cancel of a running attempt publishes `CancelAttempt` on `Node(attempt.node_id)`. Publishing happens inside the atomic transition where the backend supports it, otherwise immediately after.

### 19.4 Expiry claiming

- `claim_expired(kind, batch, claim_ttl)` atomically selects up to `batch` entries with `expires_at ≤ now` and re-schedules each to `now + claim_ttl` (hidden while being processed). It returns `Expired{id, kind, subject}`.
- The reaper then performs the corresponding transition (`resolve`, `dispatch`, …), which **removes** the entry atomically as part of the state change; or calls `ack_expired` if the subject no longer needs action (state moved on).
- If a node dies mid-processing, the entry reappears after `claim_ttl` [SD: 30 s] and another node handles it. Transitions are idempotent/stale-checked, so double handling is harmless.

### 19.5 Errors

`BackendError::{NotExecuted, Ambiguous, Conflict, Invalid, Internal}`:
- `NotExecuted`: the adapter can prove the operation had no effect (e.g. no connection, command never written to the socket).
- `Ambiguous`: timeout or connection loss after sending; the operation may or may not have executed.

Since every mutating method is idempotent (§19.1 rule 3), nodes retry both kinds with jittered backoff (max 3 tries within `3 × backend.redis.command_timeout`, capped by the call deadline [SD]) using the **same** identifiers (`call_id`, `claim_id`, attempt refs). If retries are exhausted: for `admit`, see §11.1 (`UNAVAILABLE` only if the last error is `NotExecuted`, else `INTERNAL/BACKEND_AMBIGUOUS` with the call_id); for `dispatch`, the `Dispatch` watchdog finishes the job; for `claim_invocations`, any invocations claimed but never delivered simply hit their attempt lease (`RESPONDER_LOST`/redelivery) — acceptable because they never reached a handler, and for AT_MOST_ONCE the attempt's `executed` is recorded as `UNKNOWN` conservatively.

### 19.6 Conformance suite

- Lives in `ostrel-backend` as a public test harness: `pub async fn run_conformance<B: BackendFactory>(factory)`. Each adapter crate runs it in CI (`memory` always; `redis` against a Redis/Valkey container via testcontainers [SD]).
- Uses a controllable clock: the memory backend accepts an injected `Clock`; for Redis, tests advance time by adjusting the `now` offset used by the adapter's test mode (scripts receive time via an optional argument that is honoured only when compiled with `test-clock` feature) [SD].
- Fault injection: dropped notifications (subscription returns nothing), node death between claim and transition (claim then drop), duplicate method invocations, backend unavailability for N calls.
- Test catalogue: Appendix F. Every method has positive, negative, concurrency (parallel racing callers on multiple simulated nodes) and expiry tests.

---

## 20. In-memory backend (`ostrel-backend-memory`)

- All state in one `parking_lot::Mutex<State>` [SD] (or `tokio::sync::Mutex`; methods are short and never await while holding the lock). Each method runs entirely under the lock ⇒ atomic.
- Clock: `trait Clock { fn now(&self) -> Ts; }` with `SystemClock` and `ManualClock` (tests advance it).
- Expiry indexes: `BTreeMap<(Ts, ExpiryId), ExpiryKind>` per kind; `claim_expired` moves entries to `now + claim_ttl`.
- Queues: `VecDeque` per `(op, group)` plus unassigned per op.
- Notifications: `tokio::sync::broadcast` per channel family; lossy by nature (tests also exercise polling).
- `sweep` deletes expired records (no native expiry) — capability `native_expiry = false`.
- Capabilities: `notifications: true, durable: false, multi_node: false`.
- Used by `ostrel dev`, unit/integration tests, and SDK test kits.

---

## 21. Redis backend (`ostrel-backend-redis`)

### 21.1 Supported deployments

- Redis OSS ≥ 7.0 or Valkey ≥ 7.2 [SD], standalone primary (with replicas) or Sentinel-managed. TLS and ACL users supported.
- **Redis Cluster is not supported in v1** [SD]: atomic transitions touch keys of different kinds (call record, dedup record, quota keys, queues, expiry indexes) that cannot share one hash slot in general. A future version may support Cluster by hash-tagging all per-tenant state with `{tenant}` and embedding the slot tag in `call_id`; group-level counters would then need separate handling.
- Startup checks: `maxmemory-policy` MUST be `noeviction` (eviction silently breaks correctness) — if `CONFIG GET` is permitted and the policy differs, refuse to start; if not permitted (managed Redis), log a WARN [SD]. Persistence (AOF `everysec` recommended) is the operator's choice; document data-loss implications (§22.6).
- Connection: one multiplexed command connection pool (`pool_size`), one pub/sub connection; RESP3 when available.

### 21.2 Scripts and time

- Every state transition is a Lua script loaded with `SCRIPT LOAD` at startup and invoked with `EVALSHA` (reload on `NOSCRIPT`). Scripts obtain time with `redis.call('TIME')` (converted to µs) — never from node arguments (except under the `test-clock` feature).
- Scripts use `cjson`/`cmsgpack` for structured fields. Opaque blobs (policy snapshot, payloads, forward attributes) are stored as binary fields that scripts never parse.
- Scripts PUBLISH notifications inside the script (atomic with the transition).
- Script list (one per mutating trait method): `put_revision`, `delete_contract`, `node_heartbeat`, `register`, `renew`, `deregister`, `admit`, `wait`, `dispatch`, `claim`, `complete`, `resolve`, `progress`, `cancel`, `grant`, `append`, `claim_expired`, `ack_expired`, `put_dek`, `sweep_*`.

### 21.3 Key schema

`P` = `backend.redis.key_prefix` (default `ostrel:`). Full table in Appendix D. Summary:

| Key | Type | Content |
|---|---|---|
| `P meta:layout` | string | layout version (written by `migrate`) |
| `P contracts:seq` | string | global change sequence |
| `P contracts:log` | zset | member `pkg` → score = seq of its latest change |
| `P contract:{pkg}` | hash | `latest`, `deleted`, per-revision fields `rev:{n}:hash`, `rev:{n}:meta` |
| `P contract:{pkg}:blob:{n}` | string | canonical descriptor set bytes |
| `P nodes` | zset | node_id → lease expires_at |
| `P node:{id}` | hash | NodeInfo |
| `P reg:{reg_id}` | hash | session, node, group, ops (json), capacity, advertised_credits, labels, expires_at |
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
| `P exp:{kind}` | zset | expiry id → expires_at (or claim visibility time) |
| `P dek:{dek_id}` | hash | wrapped key, provider, key ref, created_at, expires_at |
| `P audit` | stream | audit events (`XADD * MINID ~`) |

Native TTLs (`PEXPIREAT`) are set on: terminal call records/results/streams, completed dedup records, rate keys, DEKs, node/reg hashes — always in addition to explicit `expires_at` and lazy checks (L79). `members:{op}` entries are pruned lazily with `ZREMRANGEBYSCORE … -inf now` inside scripts that read them; `quota:conc:*` entries are **not** pruned by time — only by call state (missing/terminal), as described for `admit` and the `Quotas` sweeper.

### 21.4 Script semantics (key steps)

- **admit**: (0) if `admit:{call_id}` exists, return the stored admission result (idempotent replay of `Admitted`/`Attached`/`Conflict`). Every exit path below except `Throttled` stores its result in `admit:{call_id}`. (1) for each EXACT rate quota: GCRA check on `quota:rate`; on failure return `Throttled{quota, retry_after}` (no mutation). (2) dedup lookup: read `dedup:*`; treat as absent if expired or if `IN_FLIGHT` and its `call:{id}` is missing; if present → compare request hash → commit rate quotas → return `Attached` / `Conflict`. (3) new call only: for each concurrency quota require `ZCARD < max_in_flight`; only if the set is at the limit, check the 32 oldest members [SD] and remove those whose call is missing/terminal, then re-check; else return `Throttled` (no mutation). The sweeper prunes the rest (`SweepKind::Quotas`). (4) commit: rate TAT updates; create `IN_FLIGHT` dedup record (if idempotent); create `call:{id}` hash with state `ADMITTED`, the admission result, and scalar fields `stop_grace`, `group_limits`; add to `calls:active`; add `exp:CallDeadline` and `exp:Dispatch` (admitted_at + dispatch_grace); `ZADD` concurrency slots; store slot keys on the call; for streaming ops `SADD calls:node:{caller_node}`.
- **dispatch**: precondition (per branch): call not terminal and not cancelled; each target branch ∈ {ADMITTED, WAITING, BACKOFF}; for each target create `inv:{id}`, `ZADD q:{op}:{group}`, `ZADD exp:Queue`; set branch state QUEUED and `current_attempt`; store the `CollectRule` (broadcast, first dispatch); remove `exp:Dispatch`/`exp:Wait`/`exp:RetryDue` entries of the call/branch; PUBLISH `Enqueued`.
- **claim**: if `claim:{claim_id}` exists, return those invocations (replay). Otherwise for each `(op, group)` of the registration (rotating start) plus `q:{op}:*`: `ZRANGE` first 32 [SD scan window]; for each candidate: if its call/branch is terminal or cancelled, or `inv.attempt ≠ current_attempt` → delete `inv` and its queue/expiry entries (stale) and continue; skip expired (`expires_at ≤ now` → leave for the `Queue` reaper); skip `avoid_session == session` if younger than 1 s; skip if `allowed_groups` is set and excludes the registration's group; read the limit for the registration's group from the candidate call's `group_limits` (per-group value, else default, else unlimited), prune `ginflight:{op}:{group}` (`ZREMRANGEBYSCORE -inf now`) and skip the candidate when `ZCARD ≥ limit`; claim: `ZREM` queue, `ZREM exp:Queue`, `DEL inv`, `ZADD ginflight member lease_expires_at`, write attempt `att:{branch}:{n}` with reg/session/node/lease, branch state RUNNING, `ZADD exp:AttemptLease` (+ AttemptTimeout, Progress); collect invocation data (payload read from the call's init blob). Up to `max` invocations; store `claim:{claim_id}`.
- **complete**: apply §13.5 using `current_attempt` and the attempt's `stopping` marker. Any effect that **ends an attempt** (win, retry, non-current failure, stop completion) removes its `ginflight` member and its AttemptLease/AttemptTimeout/Progress/StopGrace entries. When a **branch** becomes terminal: delete its queued `inv` entries (and queue/expiry members); update collect counters; if the decided outcome is reached (§15.4), mark remaining branches: queued ones → terminal `CANCELLED/COLLECT_SATISFIED`, running ones → stopping + `CancelAttempt` notifications. When the **call** becomes terminal (all branches terminal): update the dedup record per §14.6 (cache when size ≤ limit — size passed by node), release concurrency quota slots, delete the request payload and forward blob (§27.5), remove all remaining queue/expiry entries of the call, `ZREM calls:active`, `ZADD calls:done`, set native TTL, PUBLISH `CallChanged`. If `next = RetryAt(ts)`: attempt outcome recorded, branch → BACKOFF, `ZADD exp:RetryDue`.
- **resolve**: same structure as complete for node/reaper outcomes; `Redeliver` immediately enqueues attempt+1 in the same group; `Stop` marks the attempt stopping and sets the branch's pending outcome; `StopAndRetryAt` marks the attempt stopping, advances `current_attempt`, sets BACKOFF and `exp:RetryDue`; `StopGrace` added when the call's `stop_grace` is set. After **every** attempt end (in `complete` or `resolve`, current or not): if the branch has a pending outcome and no live attempt remains → the pending outcome becomes final.
- **cancel**: if terminal or (broadcast) decided → return outcome. For **every non-terminal branch**: delete its queued invocations and its `RetryDue`/`Wait` entries; if it has no live attempt → terminal `CANCELLED` (executed per §12.5); otherwise mark each live non-stopping attempt stopping (`exp:StopGrace` if `stop_grace` set) and set pending outcome `CANCELLED` **unless a pending outcome is already set** (first pending outcome wins, §11.10 step 4b). If no live attempt remains anywhere → COMPLETED(CANCELLED) with dedup release. For broadcast also set `decided_outcome = CANCELLED` with the branch snapshot. Set `cancel`, PUBLISH `CancelAttempt` to each live attempt's node and `CallChanged`.
- **progress**: for each attempt ref: if the attempt is live (claimed, not ended) and its call is not terminal → update lease (and its `ginflight` score), node/session (and `SADD calls:node:{node}` for streaming calls when re-homed); **only if the heartbeat entry carries a progress report** (from `ctx.progress`) record it and re-arm the `Progress` expiry — and only if the attempt is not stopping (automatic heartbeats never re-arm it, §18.7) → return `CANCEL_REQUESTED{reason}` if the attempt is stopping, else `RUNNING` (this holds for non-current attempts too); otherwise `GONE`.
- **append**: check call non-terminal, channel not closed, `seq == last+1` (or identical duplicate → Duplicate), grant (`seq ≤ granted_seq`, bytes) → `XADD key 0-<seq> …`; update cum bytes, `ZADD exp:StreamIdle now+idle`; PUBLISH `StreamActivity`.

### 21.5 Operational notes

- Memory sizing: dominated by queued/in-flight payloads, cached results (dedup), and stream windows. Document a sizing formula in the ops guide [SD].
- ACL: Redis applies ACLs to commands executed inside scripts, so the Ostrel user needs every command its scripts call. Recommended rule [SD] (ACL rules apply left to right): `on >password ~P* &P* +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get` (the last is optional; without it the `noeviction` check is skipped with a warning). `&P*` grants the pub/sub channels (Redis 7 defaults to no channel access).

---

## 22. Clustering, reapers, notifications, failure handling

### 22.1 Node model

- Stateless; any node can perform any step for any call. Node identity `node_id` is fresh per process start.
- Each node heartbeats (`node_heartbeat`) every 5 s with ttl 15 s [SD]; `nodes()` feeds the UI.

### 22.2 Reapers (active expiry)

Every node runs one reaper task per `ExpiryKind`, each looping every `housekeeping.reaper_interval` (with ±20% jitter) claiming `reaper_batch` entries. Handlers (core logic; all transitions stale-checked):

| ExpiryKind | Subject | Handler |
|---|---|---|
| `NodeLease` | node | `ack`; for every streaming call in `calls:node:{node}` → `resolve(StreamInterrupted)`; publish membership refresh. Registrations of that node are left to their own leases (the responder may reconnect elsewhere). |
| `Dispatch` | call still `ADMITTED` | run §11.5 in reaper-driven mode (`dispatch`, `wait` with recheck, or pre-claim outcome → retry decision) |
| `AttemptLease` | attempt | non-current or stopping attempt → end that attempt (no retry decision, no redelivery), then apply the completion rule (pending outcome final if no live attempt remains, §11.10 step 5); otherwise ALO: `Redeliver{queue_expires_at: deadline}` if allowed (§13.6) else retry decision; AMO: `RESPONDER_LOST` → retry decision (not retryable for AMO, so final) |
| `AttemptTimeout` | current, non-stopping attempt | `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` → retry decision → `Next::StopAndRetryAt` or `Next::Stop` (§13.4) |
| `Progress` | current, non-stopping attempt | `RESPONDER_FAILED/PROGRESS_TIMEOUT` → retry decision → `Next::StopAndRetryAt` or `Next::Stop` (§18.7) |
| `StopGrace` | stopping attempt | attempt `GONE` (ended); completion rule (§11.10 step 5) |
| `Queue` | invocation | if backend `now ≥ deadline` (`resolve` returns `Stale`) → `ack` only (deadline handling decides); else remove it; `OVERLOADED` (an allowed group has live regs) or `NO_RESPONDERS` → retry decision |
| `Wait` | call | if `now ≥ deadline` → `ack` only (deadline handling decides); if still WAITING: members → dispatch; none and `now < wait_until` → reschedule at `min(wait_until, now + wait_recheck_interval)`; else `NO_RESPONDERS` → retry decision |
| `RetryDue` | call/branch | run group selection (unicast; same group for branches) and `dispatch` attempt n+1; if no usable group → `NO_RESPONDERS`/`OVERLOADED` for attempt n+1 → retry decision (§11.5) |
| `CallDeadline` | call | §11.9 (all non-terminal states incl. `ADMITTED`) |
| `StreamIdle` | stream call | `DEADLINE_EXCEEDED/IDLE_TIMEOUT`, responder attempt stopping |

"Retry decision" = §13.3 evaluated by the core from the call record's policy snapshot, producing `Next`.

### 22.3 Sweepers (passive expiry)

Every node runs sweepers every `housekeeping.sweep_interval` (backends with `native_expiry` MAY use a 10× longer interval) for: terminal calls past `expires_at`, results, dedup records, stream channels, expired registrations (also publishes `MembershipChanged`), dead node records, revisions beyond retention, DEKs past retention, audit beyond retention, idle quota keys. Sweeping is idempotent and safe to run concurrently on all nodes.

### 22.4 Notifications and polling

Node subscriptions:
- `Contracts` (always), `Membership` (always);
- `Node(self)` (always): cancel-attempt events for local sessions;
- `Queue{op, group}` and `Queue{op, "*"}` for every `(op, group)` registered by a local session;
- `Call(call_id)` for every call with a local attachment (unary waiters, stream parties), unsubscribed when done.

Polling fallbacks (always active, independent of notifications):
- attachments poll `call(call_id)` every `poll_interval` (1 s) [SD]; with notifications available a node MAY back off to 5 s for calls older than 1 min;
- registrations with credits poll `claim_invocations` every `poll_interval`;
- stream receivers poll `read` every 200 ms while they have credits to give and no notification arrived; stream senders that are blocked on credits poll `stream_state` every 200 ms [SD];
- contracts every `contracts_poll_interval`;
- AMO waiters poll `members` every `poll_interval`.

### 22.5 Clock

Expiry and deadline checks are evaluated in the backend (§19.1 rule 4). Node-local timers (attachment deadlines, retry fast-path timers, keepalives) use the offset-corrected clock (§11.1) with a 100 ms grace [SD]; the authoritative transition is always the backend's.

### 22.6 Failure scenarios

| Scenario | Behaviour |
|---|---|
| Caller's node dies during a unary call | Call continues. Caller SDK reconnects to any node and attaches by call_id with remaining deadline (§17.4). |
| Caller's node dies during a stream | Other side gets `STREAM_INTERRUPTED` (local detection or `NodeLease` reaper). Caller SDK reports the stream as interrupted. |
| Responder's node dies | Responder SDK reconnects, resumes Session (§18.2), continues in-flight unary attempts (heartbeats re-home them), delivers results to the new node. Streams interrupted. |
| Responder process dies | Attempt leases expire → `RESPONDER_LOST` (AMO) or redelivery (ALO). Registrations expire after `lease_ttl`. |
| Responder handler deadlocks but process alive | Heartbeats continue; detected only with `progress_interval` (§18.7), else at attempt timeout / call deadline. |
| Network partition responder↔Ostrel | Same as process death after `lease_ttl`; when it reconnects, its late results are discarded if another attempt already won (`ResultAck{accepted:false}`) and in-flight attempts report `GONE`. |
| Notification loss | Polling converges (§22.4). |
| Backend briefly unavailable | Admission → `UNAVAILABLE` (retry-safe, executed `NO`) only if provably not executed, else `INTERNAL/BACKEND_AMBIGUOUS` with call_id (§11.1); readiness fails after 5 s; reapers pause; results from responders are retried by SDKs (`ResultAck{retry:true}`); heartbeats fail ⇒ leases may expire during long outages ⇒ `RESPONDER_LOST`/redelivery once back (documented). |
| Redis failover (Sentinel, async replication) | Recently acknowledged writes may be lost: calls may vanish (re-attach → `NOT_FOUND`), dedup records may vanish (duplicate execution possible), quotas reset. Documented limitation; AOF + `min-replicas-to-write` reduce the window. |
| Node clock skew | No effect on correctness (backend time). |
| Two nodes reap the same entry | Visibility timeout + stale checks ⇒ one effective transition. |
| Node dies between `admit` and `dispatch` | `Dispatch` watchdog dispatches within `dispatch_grace` + reaper interval. |
| Handler ignores cancel / keeps heartbeating after deadline | Call stays stopping until the handler ends (strict L32/L33), or until `stop_grace` if configured (§11.11). |
| Network half-open between SDK and node (behind a mesh) | Application `Keepalive` frames / missing `HeartbeatAck`s trigger reconnect & re-attach/resume (§6.6). |

---

## 23. Edge: gRPC gateway protocol

### 23.1 Overview

The gRPC listener serves Ostrel's **own fixed service** `ostrel.gateway.v1.Gateway`. It never serves user contract services directly; user payloads travel as opaque bytes. The full proto is below (normative; also in `proto/ostrel/gateway/v1/gateway.proto`).

| RPC | Kind | Used by | Purpose |
|---|---|---|---|
| `Invoke` | bidi stream, one per call | callers | every exchange pattern; first client frame is `CallHeader` |
| `Attach` | bidi stream | callers | attach/re-attach to an existing request-response call |
| `Cancel` | unary | callers | cancel by call_id or (op, idempotency key) |
| `GetCall` | unary | callers | poll call status/result |
| `Session` | bidi stream, one per responder process (per node connection) | responders | registrations, invocations, results, heartbeats, credits, cancels, re-auth |

SDK identification: every RPC carries metadata `ostrel-sdk: <sdk-name>/<semver>` (e.g. `ostrel-java/1.4.2`) and `ostrel-capabilities: <comma-separated list>`; nodes apply the support window (§30.9) to every RPC, not only Sessions, and record SDK versions per client for the Control plane. A missing `ostrel-sdk` header is treated as an unknown SDK (allowed, logged) [SD].

Authentication: every RPC carries `authorization: Bearer <client access token>` metadata (unless the listener sets `require_client_auth: false`, in which case user tokens are used as on `CallHeader.on_behalf_of`). Invalid/missing → gRPC status `UNAUTHENTICATED` before any frame is processed. Outcomes of calls are carried **in frames**; the gRPC status of `Invoke`/`Attach` is `OK` whenever a `Final` frame was sent. Transport-level problems use standard gRPC statuses (`UNAVAILABLE` on drain without `Moved`, `RESOURCE_EXHAUSTED` for connection limits, `INVALID_ARGUMENT` for protocol violations such as a missing first `CallHeader`).

### 23.2 `gateway.proto`

```proto
syntax = "proto3";
package ostrel.gateway.v1;

import "google/protobuf/duration.proto";
import "google/protobuf/struct.proto";
import "google/protobuf/timestamp.proto";

service Gateway {
  rpc Invoke(stream InvokeClientFrame) returns (stream InvokeServerFrame);
  rpc Attach(stream AttachClientFrame) returns (stream InvokeServerFrame);
  rpc Cancel(CancelRequest) returns (CancelResponse);
  rpc GetCall(GetCallRequest) returns (CallStatus);
  rpc Session(stream SessionClientFrame) returns (stream SessionServerFrame);
}

// ───────────────────────────── common ─────────────────────────────
enum ExchangePattern {
  EXCHANGE_PATTERN_UNSPECIFIED = 0;
  REQUEST_RESPONSE = 1; REQUEST_STREAM = 2; STREAM_REQUEST = 3; CHANNEL = 4;
}
enum OutcomeCode {
  OUTCOME_CODE_UNSPECIFIED = 0;
  OK = 1; APP_ERROR = 2; REJECTED = 3; THROTTLED = 4; OVERLOADED = 5; NO_RESPONDERS = 6;
  UNAVAILABLE = 7; RESPONDER_LOST = 8; RESPONDER_FAILED = 9; DEADLINE_EXCEEDED = 10; CANCELLED = 11;
  STREAM_INTERRUPTED = 12; INCOMPLETE = 13; IDEMPOTENCY_CONFLICT = 14; RESULT_EXPIRED = 15; INTERNAL = 16;
}
enum Executed { EXECUTED_UNSPECIFIED = 0; NO = 1; YES = 2; UNKNOWN = 3; }
enum RejectReason {
  REJECT_REASON_UNSPECIFIED = 0;
  UNAUTHENTICATED = 1; PERMISSION_DENIED = 2; INVALID_ARGUMENT = 3; NOT_FOUND = 4;
  PAYLOAD_TOO_LARGE = 5; UNSUPPORTED = 6; POLICY_INVALID = 7; INCOMPATIBLE_CONTRACT = 8; SDK_UNSUPPORTED = 9;
}
message AppError { string type = 1; bytes payload = 2; bool retryable = 3; string message = 4; }
message Outcome {
  OutcomeCode code = 1; Executed executed = 2; RejectReason reject_reason = 3; AppError app_error = 4;
  string detail = 5; string detail_code = 6; uint32 attempts = 7;
  google.protobuf.Duration retry_after = 8; string call_id = 9;
}
message TraceContext { string traceparent = 1; string tracestate = 2; string baggage = 3; }
message Item { uint64 seq = 1; bytes payload = 2; }
message Credits { uint32 items = 1; uint64 bytes = 2; }           // additive grant
message Progress { optional uint32 percent = 1; string message = 2; google.protobuf.Timestamp at = 3; }
message BranchResult { string group = 1; Outcome outcome = 2; bytes payload = 3; }

// ───────────────────────────── callers ─────────────────────────────
message InvokeClientFrame {
  oneof frame {
    CallHeader header = 1;       // MUST be the first frame, exactly once
    Item item = 2;               // caller → responder items (STREAM_REQUEST, CHANNEL)
    Credits credits = 3;         // caller grants for responder → caller items
    HalfClose half_close = 4;
    CancelCall cancel = 5;
    Detach detach = 6;
  }
}
message CallHeader {
  string op = 1;                                     // OpId
  optional bytes payload = 2;                        // request (REQUEST_RESPONSE/REQUEST_STREAM); optional item #1 otherwise
  string on_behalf_of = 3;                           // raw user JWT, optional
  string idempotency_key = 4;                        // key_header mode
  google.protobuf.Duration timeout = 5;              // tighten only
  google.protobuf.Duration wait_for_responder = 6;   // tighten only
  uint32 max_attempts = 7;                           // tighten only (0 = policy)
  string target_group = 8;                           // TARGETED only
  map<string, string> metadata = 9;                  // allow-listed prefixes (§23.3)
  TraceContext trace = 10;
  uint32 initial_credits = 11;                       // initial grant for responder → caller items (0 = policy window)
  string descriptor_hash = 12;                       // caller's compiled contract hash (diagnostics)
  string client_request_id = 13;                     // SDK-generated per logical call (logs)
  string type_name = 14;                             // fully-qualified request message type; if set, MUST match the op's
                                                     // request type (else REJECTED/INVALID_ARGUMENT)
}
message HalfClose {}
message CancelCall { string reason = 1; }
message Detach {}

message InvokeServerFrame {
  oneof frame {
    Accepted accepted = 1;       // first server frame after admission (absent for REJECTED/THROTTLED → Final directly)
    Item item = 2;               // responder → caller items
    Credits credits = 3;         // grants for caller → responder items
    Progress progress = 4;
    BranchResult branch = 5;     // broadcast, one per branch as it completes
    Final final = 6;             // last frame
    Moved moved = 7;             // node draining: re-attach elsewhere (request-response only)
    Keepalive keepalive = 8;     // every invoke_keepalive_interval (§6.6)
  }
}
message Keepalive {}
message Accepted {
  string call_id = 1;
  bool attached = 2;                                  // joined an existing call (dedup)
  bool deprecated = 3;
  uint32 revision = 4;
  google.protobuf.Timestamp deadline = 5;             // this attachment's deadline
  google.protobuf.Duration effective_timeout = 6;
  uint32 effective_max_attempts = 7;
  google.protobuf.Duration effective_wait_for_responder = 8;
}
message Final { Outcome outcome = 1; bytes payload = 2; repeated BranchResult branches = 3; }
message Moved { string reason = 1; }

message AttachClientFrame {
  oneof frame { AttachHeader header = 1; CancelCall cancel = 2; Detach detach = 3; }
}
message AttachHeader {
  string call_id = 1;
  google.protobuf.Duration timeout = 2;               // attachment deadline (tightened to op timeout)
  TraceContext trace = 3;
  string on_behalf_of = 4;                            // optional (§17.4); the creating client may always attach
}

message CancelRequest {
  oneof selector { string call_id = 1; KeySelector key = 2; }
  string reason = 3;
  string on_behalf_of = 4;
}
message KeySelector { string op = 1; string idempotency_key = 2; }
message CancelResponse { CallStatus status = 1; }

message GetCallRequest { string call_id = 1; bool include_result = 2; string on_behalf_of = 3; }
enum CallState {
  CALL_STATE_UNSPECIFIED = 0; ADMITTED = 1; WAITING = 2; QUEUED = 3; RUNNING = 4; BACKOFF = 5; COMPLETED = 6;
}
message CallStatus {
  string call_id = 1; string op = 2; CallState state = 3; bool cancel_requested = 4;
  google.protobuf.Timestamp deadline = 5; Progress progress = 6;
  Outcome outcome = 7; bytes payload = 8; repeated BranchResult branches = 9;
}

// ───────────────────────────── responders ─────────────────────────────
message AttemptRef { string call_id = 1; string branch = 2; uint32 attempt = 3; }

message SessionClientFrame {
  oneof frame {
    Hello hello = 1;                     // MUST be first
    Register register = 2;
    Deregister deregister = 3;
    GrantInvocations grant = 4;
    Heartbeat heartbeat = 5;
    Result result = 6;
    SessionItem item = 7;                // responder → caller stream item
    SessionCredits stream_credits = 8;   // responder grants for caller → responder items
    SessionHalfClose half_close = 9;
    ReAuth reauth = 10;
    Drain drain = 11;
  }
}
message Hello {
  string sdk = 1;                        // "ostrel-rust" | "ostrel-java" | "ostrel-ts" | "ostrel-python"
  string sdk_version = 2;                // semver
  string protocol = 3;                   // "ostrel.gateway.v1"
  repeated string capabilities = 4;      // §30.9
  map<string, string> instance_labels = 5;
  Resume resume = 6;
}
message Resume { string previous_session_id = 1; repeated Register registrations = 2; repeated AttemptRef in_flight = 3; }
message Register {
  string reg_ref = 1;                    // client-chosen correlation id
  string reg_id = 2;                     // set on resume
  string group = 3;
  repeated string ops = 4;
  uint32 capacity = 5;
  bytes descriptor_set = 6;              // canonical FileDescriptorSet of the ONE contract all `ops` belong to
  string descriptor_hash = 7;
}
message Deregister { string reg_id = 1; }
message GrantInvocations { string reg_id = 1; uint32 n = 2; }   // additive
message Heartbeat { repeated AttemptHeartbeat in_flight = 1; repeated RegCredits regs = 2; }
message AttemptHeartbeat { AttemptRef ref = 1; Progress progress = 2; }   // progress optional (set only on ctx.progress)
message RegCredits { string reg_id = 1; uint32 free_credits = 2; }
message Result {
  AttemptRef ref = 1;
  oneof result { bytes payload = 2; AppError app_error = 3; Failure failure = 4; CancelAck cancelled = 5; }
}
message Failure { string detail = 1; string detail_code = 2; }
message CancelAck {}
message SessionItem { AttemptRef ref = 1; uint64 seq = 2; bytes payload = 3; }
message SessionCredits { AttemptRef ref = 1; uint32 items = 2; uint64 bytes = 3; }
message SessionHalfClose { AttemptRef ref = 1; }
message ReAuth { string access_token = 1; }
message Drain {}

message SessionServerFrame {
  oneof frame {
    Welcome welcome = 1;
    Registered registered = 2;
    RegisterFailed register_failed = 3;
    Invocation invocation = 4;
    HeartbeatAck heartbeat_ack = 5;
    ResultAck result_ack = 6;
    CancelInvocation cancel = 7;
    SessionItem item = 8;                  // caller → responder items
    SessionCredits stream_credits = 9;     // grants for responder → caller items
    SessionHalfClose half_close = 10;      // caller half-closed
    StreamEnd stream_end = 11;             // stream terminated by Ostrel (cancel, interrupt, deadline, idle)
    ReAuthOk reauth_ok = 12;
    GoAway go_away = 13;
  }
}
message Welcome {
  string session_id = 1; string node_id = 2; repeated string capabilities = 3;
  google.protobuf.Duration lease_ttl = 4; google.protobuf.Duration heartbeat_interval = 5;
  google.protobuf.Timestamp token_expires_at = 6;
  SdkStatus sdk_status = 7;                // SUPPORTED | DEPRECATED (warn) ; unsupported → session closed
  repeated AttemptRef gone = 8;            // resumed attempts that are no longer valid
}
enum SdkStatus { SDK_STATUS_UNSPECIFIED = 0; SUPPORTED = 1; DEPRECATED = 2; }
message Registered { string reg_ref = 1; string reg_id = 2; google.protobuf.Timestamp lease_expires_at = 3; }
message RegisterFailed { string reg_ref = 1; RejectReason reason = 2; repeated string violations = 3; }
message Invocation {
  AttemptRef ref = 1;
  string op = 2;
  uint32 revision = 3;
  ExchangePattern exchange_pattern = 4;
  google.protobuf.Timestamp deadline = 5;
  uint32 attempt = 6;
  string idempotency_key = 7;
  optional bytes payload = 8;
  map<string, string> metadata = 9;
  TraceContext trace = 10;                 // context of Ostrel's attempt span
  Identity client = 11;
  Identity user = 12;                      // empty if no on-behalf-of identity
  string tenant = 13;
  string forwarded_token = 14;             // only if op has forward_token: true
  uint32 initial_credits = 15;             // initial grant for responder → caller items
  google.protobuf.Timestamp lease_expires_at = 16;
  repeated string declared_errors = 17;
  google.protobuf.Duration progress_interval = 18;   // unset = no progress requirement
  google.protobuf.Timestamp attempt_deadline = 19;   // claimed_at + attempt_timeout, unset if none
  string request_type = 20;                          // fully-qualified request message type
  string response_type = 21;                         // fully-qualified response message type
  StreamLimits stream = 22;                          // streaming ops only
}
message StreamLimits { uint32 window_items = 1; uint64 window_bytes = 2; uint64 max_item_bytes = 3; uint64 max_items = 4; }
message Identity { string id = 1; google.protobuf.Struct attributes = 2; map<string, string> labels = 3; }
message HeartbeatAck { repeated RegState registrations = 1; repeated AttemptState attempts = 2; }
message RegState { string reg_id = 1; bool live = 2; google.protobuf.Timestamp lease_expires_at = 3; }
message AttemptState {
  AttemptRef ref = 1;
  enum State { STATE_UNSPECIFIED = 0; RUNNING = 1; CANCEL_REQUESTED = 2; GONE = 3; }
  State state = 2; string cancel_reason = 3;
}
message ResultAck { AttemptRef ref = 1; bool accepted = 2; bool retry = 3; }
message CancelInvocation { AttemptRef ref = 1; string reason = 2; }
message StreamEnd { AttemptRef ref = 1; Outcome outcome = 2; }
message ReAuthOk { google.protobuf.Timestamp expires_at = 1; }
message GoAway { string reason = 1; google.protobuf.Duration reconnect_after = 2; }
```

### 23.3 Frame rules

1. `Invoke`: the first client frame MUST be `header`. For `REQUEST_RESPONSE` the payload MUST be in the header. The node replies `Accepted` (or `Final` for REJECTED/THROTTLED/IDEMPOTENCY_CONFLICT). For `REQUEST_RESPONSE`, the client may then only send `cancel` or `detach`; any other frame → stream error `INVALID_ARGUMENT`.
2. Items carry contiguous `seq` from 1 per direction (if `CallHeader.payload` is present for `STREAM_REQUEST`/`CHANNEL`, it is item 1). The node assigns nothing; SDKs number items.
3. Credits are additive. The node never sends more items than granted (items and bytes). Initial grants: caller → node via `CallHeader.initial_credits` (default policy `window_items`/`window_bytes`); node → caller (`Credits`) mirrors the responder's grants.
4. `Final` is always the last server frame; the server then completes the RPC with status OK.
5. Custom metadata (`CallHeader.metadata`): keys lowercase, MUST start with one of `metadata.allowed_prefixes`, ≤ `metadata.max_entries`, total ≤ `metadata.max_total_bytes`; forwarded unchanged to responders in `Invocation.metadata`. Ostrel-reserved names never forwarded: `authorization`, `ostrel-*`, `grpc-*`, `traceparent`, `tracestate`, `baggage`.
6. `Session`: first client frame MUST be `hello`; until `welcome`, no other frames. Multiple `register` frames allowed. The node sends `invocation` only for registrations with credits. `result` for an attempt not owned by this session's registrations (and not resumed) → `ResultAck{accepted:false}`.
7. Keepalive: HTTP/2 PING both ways (§6.6). Session heartbeats are independent of PINGs.
8. Max message size: listener default 32 MiB [SD] (≥ caps + framing).

### 23.4 Session invocation mapping

| Exchange pattern | Node → responder | Responder → node |
|---|---|---|
| request-response | `Invocation(payload)` | `Result` |
| request-stream | `Invocation(payload, initial_credits)` | `SessionItem`*, then `Result` (payload empty = OK end; or error) |
| stream-request | `Invocation(payload?)`, `SessionItem`*, `SessionHalfClose` | `SessionCredits`*, `Result(payload)` |
| channel | `Invocation(payload?)`, `SessionItem`*, `SessionHalfClose`? | `SessionItem`*, `SessionCredits`*, `SessionHalfClose`?, `Result` |

`StreamEnd` tells the responder the stream was terminated (cancel/interruption/deadline/idle); the SDK cancels the handler context and stops sending.

---

## 24. Edge: HTTP + SSE API

### 24.1 Scope

The HTTP listener supports `REQUEST_RESPONSE` (unicast and broadcast) and `REQUEST_STREAM`. `STREAM_REQUEST` and `CHANNEL` are **not** supported in v1 (`REJECTED/UNSUPPORTED`). All paths are under `/v1`.

### 24.2 Authentication and headers

| Listener `require_client_auth` | `Authorization` | User token |
|---|---|---|
| `true` | `Bearer <client access token>` | `Ostrel-On-Behalf-Of: Bearer <user JWT>` (optional) |
| `false` | `Bearer <user JWT>` (required if `accept_user_auth`) | — (client identity is anonymous: `client.id = ""`, no labels) |

Request headers (all optional):

| Header | Meaning |
|---|---|
| `Content-Type` | `application/json` (default) or `application/x-protobuf` (also accepted: `application/protobuf`) |
| `Accept` | `application/json`, `application/x-protobuf`, `text/event-stream` |
| `Idempotency-Key` | key for `key_header` ops |
| `Ostrel-Timeout` | humantime duration, tighten only |
| `Ostrel-Wait-For-Responder` | humantime duration, tighten only |
| `Ostrel-Max-Attempts` | integer, tighten only |
| `Ostrel-Target-Group` | TARGETED only |
| `Prefer` | `respond-async` → async mode; `wait=<seconds>` for long-poll GETs (RFC 7240) |
| `traceparent`, `tracestate`, `baggage` | W3C trace context |
| `<allowed prefix>*` | custom metadata (§23.3 rule 5), e.g. `X-Ostrel-Meta-Region` |

Response headers: `Ostrel-Call-Id`, `Ostrel-Outcome` (code), `Ostrel-Attempts`, `Deprecation` (if deprecated), `Retry-After` and `RateLimit-Policy`/`RateLimit` (IETF httpapi ratelimit headers draft) on 429/503 [SD], `Preference-Applied` when `Prefer` honoured.

### 24.3 Request-response

`POST /v1/ops/{package}.{Service}/{Method}` — e.g. `POST /v1/ops/acme.orders.v1.Orders/Create`.

- Body: the request message (JSON per proto3 JSON mapping, or binary protobuf). JSON is transcoded to protobuf with the call's revision descriptors; responders always receive protobuf.
- **Sync** (default): the node waits up to `min(attachment deadline, http.max_sync_wait)`. If the call completes, the response is returned (§24.7). If `max_sync_wait` elapses first, the node responds `202 Accepted` with `Location` (auto-async, `Preference-Applied` absent) [SD] — long synchronous requests are fragile through proxies.
- **Async**: `Prefer: respond-async` → after admission, `202 Accepted`, `Location: /v1/calls/{call_id}`, `Ostrel-Call-Id`, body `{"callId": "...", "state": "QUEUED"}`.
- Broadcast ops: with `Accept: application/json` the node waits for the call to finish and returns `{"outcome": {...}, "branches": [{"group": "...", "outcome": {...}, "result": {...}}]}`; with `Accept: text/event-stream` it streams `branch` events then `final`.

### 24.4 Call resources

| Method & path | Purpose |
|---|---|
| `GET /v1/calls/{call_id}` | Status JSON (`CallStatus` in JSON form, result included if completed and retained). `Prefer: wait=N` (≤ 60 s) long-polls until state changes or N elapses. |
| `GET /v1/calls/{call_id}/events` | SSE: `progress`, `branch`, `final`; on drain `reconnect`. On (re)connect the current state is sent first. |
| `POST /v1/calls/{call_id}:cancel` | Body `{"reason": "..."}` → 200 with `CallStatus`. |
| `POST /v1/ops/{op}:cancel` | Body `{"idempotencyKey": "...", "reason": "..."}` → 200 with `CallStatus`, 404 if no record in the caller's scope. |

Authorization for call resources: §17.4 (scope rule) and §17.2 (cancel).

### 24.5 Request-stream over SSE

`POST /v1/ops/{op}` with `Accept: text/event-stream` on a `REQUEST_STREAM` op:

```
event: accepted
data: {"callId":"c_01J…","deadline":"2026-12-03T10:00:00Z"}

id: 1
event: item
data: {"orderId":"o-1","status":"SHIPPED"}

event: progress
data: {"percent":40}

event: final
data: {"outcome":{"code":"OK","executed":"YES","attempts":1}}
```

- `id` = item seq. SSE resumption (`Last-Event-ID`) is **not** supported (streams cannot resume); a reconnect starts a new call.
- Backpressure: the node grants credits to the responder only as the HTTP response body drains (bounded by `window_items`/`window_bytes`).
- Keepalive comment `: ka` every `sse_keepalive_interval`.
- Drain/interruption: `event: final` with `STREAM_INTERRUPTED` if possible, then close.

### 24.6 JSON mapping

- proto3 canonical JSON mapping: lowerCamelCase `json_name` on output; both `json_name` and original field names accepted on input; int64/uint64 as strings; bytes base64; enums by name (numbers accepted on input); well-known types per spec.
- Unknown JSON keys → `REJECTED/INVALID_ARGUMENT` (problem detail lists them) unless `json_unknown_fields: IGNORE`.
- Max JSON nesting depth 64 [SD]; max body `http.max_body_bytes` and op `max_request_bytes` (the smaller applies, measured on the transcoded protobuf for the op limit).
- Declared application errors are rendered as JSON of their message type.

### 24.7 Status code mapping

| Outcome | HTTP |
|---|---|
| `OK` | 200 (body = response JSON/protobuf) |
| `APP_ERROR` | 422 (problem+json with `appError`) [SD] |
| `REJECTED/UNAUTHENTICATED` | 401 (`WWW-Authenticate: Bearer`) |
| `REJECTED/PERMISSION_DENIED` | 403 |
| `REJECTED/INVALID_ARGUMENT` | 400 |
| `REJECTED/NOT_FOUND` | 404 |
| `REJECTED/PAYLOAD_TOO_LARGE` | 413 |
| `REJECTED/UNSUPPORTED` | 415 (unsupported content type) or 400 (exchange pattern not supported on HTTP; `detailCode: PATTERN_UNSUPPORTED`) |
| `REJECTED/POLICY_INVALID` | 503 |
| `THROTTLED` | 429 + `Retry-After` |
| `OVERLOADED` | 503 + `Retry-After` |
| `NO_RESPONDERS` | 503 |
| `UNAVAILABLE` | 503 |
| `RESPONDER_LOST`, `RESPONDER_FAILED` | 502 |
| `DEADLINE_EXCEEDED` | 504 |
| `CANCELLED` | 409 [SD] |
| `IDEMPOTENCY_CONFLICT` | 409 |
| `RESULT_EXPIRED` | 410 |
| `INCOMPLETE` | 502 [SD] (problem+json with a `branches` array of per-branch outcomes/results) |
| `INTERNAL` | 500 |

Error bodies are RFC 9457 `application/problem+json`:

```json
{
  "type": "urn:ostrel:outcome:RESPONDER_LOST",
  "title": "Responder lost",
  "status": 502,
  "detail": "the responder stopped heartbeating",
  "callId": "c_01J…",
  "outcome": { "code": "RESPONDER_LOST", "executed": "UNKNOWN", "detailCode": "", "attempts": 2 },
  "appError": null,
  "retryAfterMs": null
}
```

### 24.8 Visibility labels and servability

- Ops declare `expose` labels (default `["internal"]`). A listener serves the labels in its `expose` list.
- A call arriving on a listener for an op whose effective `expose` shares no label with the listener → `REJECTED/NOT_FOUND`.
- Listener capability matrix: `grpc` supports all exchange patterns and both dispatch modes; `http` supports `REQUEST_RESPONSE` (unicast & broadcast) and `REQUEST_STREAM`.
- **Servability rule** (registry, §9.5 step 8): for each label in an op's `expose`, at least one listener serving that label MUST support the op's exchange pattern; otherwise the push is rejected (`NOT_SERVABLE`). Labels not served by any listener → rejected [SD].

### 24.9 CORS

Disabled by default. A listener MAY set `http.cors: {allowed_origins: [...], max_age: ...}` [SD] for browser callers of the public API.

---

## 25. Authentication & authorization

### 25.1 Surfaces

| Surface | Who | Ostrel's role | Token source |
|---|---|---|---|
| **Client auth** | workloads (callers, responders) | OAuth 2.0 **authorization server** (client credentials grant) and resource server for its own tokens | Ostrel-issued JWT access tokens |
| **User auth** | end users on whose behalf calls are made | **resource server** | external OIDC issuers (JWKS) |
| **Control auth** | operators, CI, CLI, UI, MCP clients | **resource server** (+ OIDC relying party for UI login) | external OIDC issuers (JWKS) |

All JWT validation: reject `alg: none` and all HMAC algorithms; accepted algorithms per issuer (default `RS256, PS256, ES256, EdDSA`) [SD]; validate `iss` exactly, `aud` contains a configured audience, `exp` and `nbf` with `clock_skew` (default 30 s), `iat` not in the future beyond skew.

### 25.2 Client auth (Ostrel as authorization server)

#### 25.2.1 Endpoints (served on listeners with `serve_oauth: true` and on the control port)

| Endpoint | Description |
|---|---|
| `POST /oauth2/token` | RFC 6749 token endpoint, `grant_type=client_credentials` only. |
| `GET /.well-known/oauth-authorization-server` | RFC 8414 metadata. |
| `GET /.well-known/openid-configuration` | The same RFC 8414 document (L98). |
| `GET /.well-known/jwks.json` | Public keys of `active` + `verify_only` signing keys. |

Metadata fields: `issuer`, `token_endpoint`, `jwks_uri`, `response_types_supported: []` (REQUIRED by RFC 8414; empty because no authorization endpoint exists), `grant_types_supported: ["client_credentials"]`, `token_endpoint_auth_methods_supported: ["client_secret_basic", "client_secret_post", "private_key_jwt"]`, `token_endpoint_auth_signing_alg_values_supported`. Ostrel is **not** an OpenID Provider (it issues no ID tokens); the document served at `/.well-known/openid-configuration` (required by L98 for discovery) is the same authorization-server metadata, not full OP metadata. Client-credentials libraries only need `issuer`, `token_endpoint` and `jwks_uri`; strict OIDC RP libraries are not a supported use. No refresh tokens are issued; clients request new tokens with their credentials (SDKs do this automatically at ~2/3 of token lifetime).

Errors follow RFC 6749 §5.2 (`invalid_client` → 401, `invalid_request`, `unsupported_grant_type`, `invalid_scope`). The endpoint is rate-limited per client_id and per source IP (node-local, 20 req/s burst 40 [SD]).

#### 25.2.2 Client authentication methods

1. **Federated client assertion (RFC 7523 JWT bearer client assertion from a trusted external issuer)** — recommended default in Kubernetes.
   - Request: `client_assertion_type=urn:ietf:params:oauth:client-assertion-type:jwt-bearer`, `client_assertion=<external JWT>`, optional `client_id`.
   - Ostrel finds the federation entry whose `issuer` equals the assertion's `iss`, verifies signature (issuer JWKS), `aud` contains the entry's `audience`, `exp`/`nbf`, then evaluates the entry's optional `condition` (CEL bool over `claims`) and its `client_id` CEL expression (string over `claims`). The resulting client_id MUST exist in the client registry with this federation entry listed in its `methods.federation`, and be enabled. If a `client_id` parameter was sent, it MUST equal the mapped value.
   - **Kubernetes preset** (documented example): pods mount a projected ServiceAccount token with `audience: ostrel` and `expirationSeconds: 3600`; the SDK reads it from `/var/run/secrets/ostrel/token` [SD path, configurable] on every token request. Federation entry: `issuer` = the cluster's service-account issuer (e.g. `https://kubernetes.default.svc.cluster.local`, or the EKS/GKE/AKS OIDC issuer URL), `jwks_uri` = the cluster JWKS endpoint (in-cluster `https://kubernetes.default.svc/openid/v1/jwks` with the cluster CA, which may require binding the ClusterRole `system:service-account-issuer-discovery` to Ostrel's service account; or the public OIDC JWKS URL of managed clusters), `client_id: "claims.sub"` → `system:serviceaccount:<ns>:<sa>`. The same mechanism covers GitHub Actions OIDC, cloud workload identity, etc.
2. **`private_key_jwt`** (RFC 7523 §2.2 / OIDC client authentication): assertion with `iss = sub = client_id`, `aud` = token endpoint URL or issuer, `exp` ≤ 5 min in the future, `jti` required. Verified against the client's registered public JWKS (inline) or `jwks_uri` (fetched and cached). Replay: `jti` cached node-locally until `exp` [SD; cross-node replay within the ≤ 5 min window is an accepted limitation].
3. **`client_secret`** (`client_secret_basic` or `client_secret_post`): verified against an argon2id PHC hash from the registry (`hash` inline — hashes are not secrets — or `hash_env`/`hash_file`). Recommended for dev/legacy only.

mTLS client authentication is out of scope (Linkerd terminates TLS before Ostrel).

#### 25.2.3 Client registry (config file)

```yaml
auth:
  client:
    issuer: https://ostrel.internal.acme.com    # `iss` of issued tokens; token_endpoint = issuer + /oauth2/token unless token_endpoint set
    audience: ostrel-prod                       # `aud` of issued tokens; [SD] default = cluster.name
    token_ttl: 15m                              # default 15m
    signing_keys_env: OSTREL_SIGNING_KEYS       # or signing_keys_file
    federation:
      - name: k8s
        issuer: https://kubernetes.default.svc.cluster.local
        jwks_uri: https://kubernetes.default.svc/openid/v1/jwks
        jwks_ca_file: /var/run/secrets/kubernetes.io/serviceaccount/ca.crt
        jwks_bearer_token_file: /var/run/secrets/kubernetes.io/serviceaccount/token   # optional
        audience: ostrel
        condition: "claims.sub.startsWith('system:serviceaccount:')"
        client_id: "claims.sub"
    clients:
      - id: "system:serviceaccount:payments:billing-worker"
        enabled: true
        labels: { team: payments, tenant: acme, env: prod }
        methods:
          federation: [k8s]
      - id: legacy-batch
        labels: { team: data }
        methods:
          client_secret: { hash: "$argon2id$v=19$m=19456,t=2,p=1$…" }
      - id: partner-gateway
        methods:
          private_key_jwt: { jwks_uri: https://partner.example.com/jwks.json }
    clients_files: [/etc/ostrel/clients/*.yaml]   # optional extra files, same schema (list of clients)
```

Changes require a restart (no hot reload in v1).

#### 25.2.4 Issued access tokens

JWT per RFC 9068: header `{alg: EdDSA (default) | ES256, kid, typ: "at+jwt"}`; claims `iss`, `sub` = client_id, `client_id`, `aud`, `iat`, `nbf`, `exp` (= iat + token_ttl), `jti`, `ostrel_labels` (the client's labels at issuance). On validation, Ostrel uses **current registry labels** (authoritative) for `client.labels` in CEL; the token copy is informational.

#### 25.2.5 Signing keys

- Provided via env var (`signing_keys_env`, typically from a k8s Secret) or file (`signing_keys_file`). Format:
  ```json
  {"keys":[
    {"kid":"sk-2026-12","status":"active","jwk":{"kty":"OKP","crv":"Ed25519","d":"…","x":"…"}},
    {"kid":"sk-2026-09","status":"verify_only","jwk":{"kty":"OKP","crv":"Ed25519","x":"…"}}
  ]}
  ```
- Exactly one `active` key (signs); any number of `verify_only` keys (validate only; published in JWKS). `ostrel keygen --kind signing` generates entries.
- **Rotation procedure** (documented in ops guide): (1) add the new key as `verify_only`, rolling restart (all nodes now accept it); (2) promote it to `active` and demote the old key to `verify_only`, rolling restart; (3) after `token_ttl` + clock skew has passed, remove the old key, rolling restart.

#### 25.2.6 Validation on the data plane

On every `Invoke`/`Attach`/`Cancel`/`GetCall` RPC start, every `Session` start and every `ReAuth`, and every HTTP request: verify signature with local keys, `typ`, `iss`, `aud`, time claims; then check the **client registry**: client exists and `enabled`. A disabled/removed client is rejected immediately after the restart that applied the change, even with an unexpired token (no separate revocation mechanism). Long-running `Invoke` streams are validated at start only; `Session`s must `ReAuth` before token expiry (§18.1).

### 25.3 User auth (on-behalf-of)

```yaml
auth:
  user:
    issuers:
      - name: keycloak
        issuer: https://kc.acme.com/realms/main
        jwks_uri: https://kc.acme.com/realms/main/protocol/openid-connect/certs   # optional; else OIDC discovery
        audiences: [ostrel-api]
        algorithms: [RS256, ES256]
        clock_skew: 30s
        attributes:                       # CEL over `claims`; result types: string | list<string> | bool | int
          subject: "claims.sub"
          tenant:  "claims['https://acme.com/tenant']"
          roles:   "claims.realm_access.roles"
          scopes:  "claims.scope.split(' ')"
          email:   "claims.email"
        required_attributes: [subject]
    jwks:
      refresh_interval: 10m               # periodic refresh
      min_refetch_interval: 30s           # refetch on unknown kid at most this often per issuer
      fetch_timeout: 5s
```

- The issuer is selected by the token's `iss` (read before verification, then verified against that issuer's keys only).
- **Automatic attributes**: `issuer` (the validated `iss`) and `issuer_name` (the config `name`) are always set; mappings cannot override them.
- **Attribute mapping**: each attribute expression is evaluated with `claims` bound to the verified claim set. An evaluation error or missing claim makes that attribute **absent**; a missing `required_attributes` entry → `REJECTED/UNAUTHENTICATED`. All issuers map into one normalized attribute namespace, so rules are written once against `user.*` regardless of IdP.
- **Uses of attributes**: authz rules, dedup scope, quota keys, `TARGETED` group derivation, tenant resolution, audit log, opt-in trace/log attributes (`observability.trace_user_attributes`, `log_user_attributes`), forwarding to responders (§25.8).
- User tokens are validated at admission (and at attach/cancel/get when supplied — they are optional there, §17.4); expiry during a running call does not affect it.
- Responder Sessions never carry user tokens.

### 25.4 Control auth

```yaml
auth:
  control:
    issuers:                               # humans' IdP and CI OIDC providers
      - name: corp
        issuer: https://login.acme.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", email: "claims.email", groups: "claims.groups" }
      - name: github
        issuer: https://token.actions.githubusercontent.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", repository: "claims.repository", ref: "claims.ref" }
    roles:                                 # CEL bool over `control` attributes; admin ⊇ operator ⊇ viewer
      viewer:   "has(control.email)"
      operator: "'ostrel-operators' in control.groups"
      admin:    "'ostrel-admins' in control.groups"
    ui:
      issuer: corp                         # which issuer the UI logs in with
      client_id: ostrel-ui
      client_secret_env: OSTREL_UI_CLIENT_SECRET
      scopes: [openid, profile, email, groups]
      redirect_path: /ui/auth/callback
    cli:
      issuer: corp
      client_id: ostrel-cli                # public client; device authorization grant (RFC 8628) or loopback PKCE
```

- **Admin API / MCP**: `Authorization: Bearer <JWT>` from any control issuer.
- **UI**: OIDC authorization code flow with PKCE; Ostrel is the relying party; the session is an encrypted, signed cookie (key from `control.session.cookie_key_env|file`, AES-256-GCM; `HttpOnly; Secure; SameSite=Lax`; TTL `session.ttl`). State-changing UI requests (htmx POSTs) require a CSRF token (double-submit) [SD].
- **CLI**: `ostrel ctl login` uses device authorization grant (or loopback PKCE if the IdP lacks it) and caches the token in `~/.config/ostrel/credentials.json` (0600); `OSTREL_TOKEN` env overrides (CI).
- **MCP**: OAuth 2.1 bearer tokens per the MCP authorization specification; Ostrel serves Protected Resource Metadata (RFC 9728) at `/.well-known/oauth-protected-resource` on the control port, listing the control issuers; unauthenticated requests get `401` with `WWW-Authenticate: Bearer resource_metadata="…"`.
- Role evaluation happens per request from the token's attributes (UI: from the ID token claims stored in the session).

### 25.5 Tenancy

Single backend; the tenant is an attribute resolved per call by `tenancy.tenant` (CEL string; environment: `client`, `user`). Default [SD]:

```cel
has(user.tenant) ? user.tenant : ("tenant" in client.labels ? client.labels["tenant"] : "")
```

The tenant (possibly `""`) is used in: default dedup scope, quota keys (`key: "tenant"`), `TARGETED` group derivation (`target: "'tenant-' + tenant"`), authz rules, audit, logs (`observability.logs.include_tenant`), KMS DEK scoping (§27). Responders are not bound to tenants; tenant-pinned responders are achieved with `TARGETED` groups plus `authz.serve` rules on `group`.

### 25.6 CEL

#### 25.6.1 Environments

| Context | Variables |
|---|---|
| attribute mapping, federation `client_id`/`condition` | `claims` (map) |
| `tenancy.tenant` | `client`, `user` |
| `authz.call`, `group_selection.target`, quota `key` | `client`, `user`, `tenant`, `request`, `op`, `now` |
| `idempotency.scope` (and the default scope) | `client`, `user`, `tenant`, `op` (identity only — no `request`, §14.3) |
| `authz.serve` | `client`, `op`, `group`, `now` |
| `authz.cancel` | `call`, `caller`, `op`, `now` |
| control roles, registry ownership | `control`, `now` |

Types: `client` = `{id: string, labels: map(string,string)}`; `user` = `map(string, dyn)` of attributes (empty map when no user token); `tenant` = string; `request` = the request message, typed from the op's descriptor (field access by proto field name); `op` = `{id, package, service, method}`; `group` = string; `call` = `{id, op, tenant, scope, client_id, user_issuer, user_subject}`; `caller` = `{client: client, user: user, tenant, scope}` where `caller.scope` is computed with the target op's scope expression; `control` = `map(string, dyn)`; `now` = timestamp.

Functions: CEL standard library plus the `strings` extension (`split`, `lowerAscii`, `upperAscii`, `replace`, `trim`, `join`) and `matches` (RE2) [SD].

#### 25.6.2 Limits

`auth.cel.max_expression_length`, `max_cost` (evaluation cost budget; exceeding → evaluation error), `eval_timeout`.

#### 25.6.3 Errors

Runtime evaluation errors: in authz rules → treated as **deny** (`REJECTED/PERMISSION_DENIED`), logged at WARN with call_id and expression id; in scope/target/quota-key/tenant expressions → `REJECTED/INVALID_ARGUMENT` [SD]; in attribute mappings → attribute absent.

#### 25.6.4 Compile-time checking

All expressions are compiled at config load (config expressions) or contract push (contract expressions). Type-checking requirements:
- references to `request.<path>` MUST resolve against the request message descriptor (field names, nested messages, repeated/map types); unknown fields are errors;
- references to unknown top-level variables are errors;
- functions must exist with matching arity.
If the chosen CEL library (e.g. `cel-interpreter`) lacks a full static type checker, Ostrel MUST implement an AST-walking reference checker for the rules above, and additionally evaluate each contract expression once against a synthesized default instance of the request (all fields default) and empty identities to surface type errors at push time (evaluation errors that stem only from absent map keys are tolerated).

### 25.7 Authorization rules

- `authz.call` — evaluated at admission (§11.1 step 7). Absent → `auth.authz.default_call` (default `"false"`, i.e. deny). It is not re-evaluated for `GetCall`/`Attach`, which use the scope rule (§17.4) [SD].
- `authz.serve` — evaluated per op at registration with `group`. Absent → `auth.authz.default_serve` (default deny).
- `authz.cancel` — evaluated for cancel requests. Absent → `auth.authz.default_cancel` (default: same creating client or same non-empty scope, §17.2). Control-plane operators/admins bypass.
- `ostrel dev` uses `"true"` as the default for call/serve.

### 25.8 Identity forwarding to responders

Each `Invocation` carries `client {id, labels}`, `user {id = subject, attributes}` (normalized attributes, not raw claims) and `tenant`. If the op sets `forward_token: true`, the raw on-behalf-of JWT is included in `forwarded_token`; it is stored in the call record encrypted when payload encryption is configured, and deleted when the call becomes terminal. Raw client tokens are never forwarded.

---

## 26. Quotas & capacity

### 26.1 Caller quotas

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

### 26.2 Semantics

- **Rate** (GCRA): emission interval `T = 1/rate_per_second`, tolerance `τ = T × (burst − 1)`. Stored state: theoretical arrival time `TAT`. Allow iff `now ≥ TAT − τ`; then `TAT' = max(TAT, now) + T`. On deny, `retry_after = TAT − τ − now`.
- **Concurrency**: number of non-terminal calls created under the key. A slot is taken when a new call is admitted (not on dedup attach) and released when the call becomes terminal; as a safety net, slots whose call record is missing or terminal are pruned lazily whenever the key is checked (no time-based expiry, since calls may legitimately run past their deadline while stopping).
- Checked at admission after authentication, validation and authorization, **before** the dedup claim. Rejection → `THROTTLED` with `retry_after`, no call record, no dedup record.
- Quota keys are stored hashed: `sha256(quota_name || 0x00 || key)`.

### 26.3 Modes

- `exact` (default): enforced atomically in the backend inside `admit`.
- `local`: each node enforces `limit / N` locally (N = live node count from `nodes()`, refreshed every 10 s; rate and burst divided, concurrency divided and rounded up) with no backend round trip. Approximate; opt-in for hot ops. Local concurrency slots are reserved before `admit` and released immediately if `admit` returns `Attached`/`Conflict`/`Throttled`, so dedup attaches never hold them.

### 26.4 Responder capacity and group concurrency

- **Capacity** = invocation credits (pull model, §18.5). Ostrel only dispatches to (i.e. lets claim) registrations with credits; load follows free capacity.
- **`group_max_in_flight`**: maximum concurrent running attempts of an op in one group across all responders (protects shared downstreams). Value: op policy, overridden per group by `config.groups.overrides` (both carried in the PolicySnapshot's group-limit map, §10.2). Enforced at claim time over a per-(op, group) **set of running attempts** scored by attempt-lease expiry: an attempt is added when claimed and removed by every transition that ends it (§21.4); expired members are pruned lazily, so a lost node can never leak slots.
- When every registration of the target group is at capacity or the group is at `group_max_in_flight`, the invocation waits in the queue up to its queue expiry (`wait_for_responder`, min `claim_grace`) and then ends `OVERLOADED` (retry-safe).

---

## 27. Payload handling & encryption at rest

### 27.1 What is stored

Request payloads, results, cached dedup results/errors, stream items, app error payloads, custom metadata, forwarded identity blobs and forwarded raw tokens. Ostrel-readable metadata (op, states, timestamps, `expires_at`, hashes, ids) is always plaintext.

### 27.2 Encryption (optional)

- Enabled by `crypto.payload_encryption.provider` ≠ `none` **and** the op's effective `encrypt_payloads: true` (cluster default may set it true for all ops). When a provider is configured, forwarded raw tokens are always encrypted regardless of `encrypt_payloads` [SD].
- Algorithm: AES-256-GCM, 96-bit random nonces, applied by the core before data reaches the backend (so it is identical for every backend).
- Envelope format (binary):
  `0x01 (version) | provider (u8: 1 static, 2 aws-kms) | dek_id_len (u8) | dek_id (utf-8) | nonce (12 B) | ciphertext || tag (16 B)`
- Associated data: `"ostrel-v1" 0x00 call_id 0x00 op_id 0x00 purpose 0x00 seq` where `purpose ∈ {request, result, app_error, item_up, item_down, metadata, forward, token}` and `seq` is the stream item seq or `0`. Ciphertexts therefore cannot be moved between calls, purposes or positions.
- Default: **off**. At startup, if the backend connection is not TLS, a WARN is logged (regardless of encryption).

### 27.3 Key providers

Trait (in `ostrel-crypto`):

```rust
#[async_trait]
pub trait KeyProvider: Send + Sync {
    fn id(&self) -> u8;
    async fn new_dek(&self, scope: &DekScope) -> Result<(DekPlain, WrappedDek)>;   // generate + wrap
    async fn unwrap(&self, w: &WrappedDek) -> Result<DekPlain>;
}
```

DEK lifecycle (common to all providers):
1. A node creates a DEK per **DEK scope** on first need; wrapped DEK is stored in the backend (`put_dek`) under `dek_id` (`d_` + UUIDv7) **before** first use.
2. The plaintext DEK is cached in memory (zeroized on eviction).
3. Rotation: a node retires its current DEK for a scope after `dek_rotation.max_age` (default 1 h) or `dek_rotation.max_uses` encryptions (default 2^24 [SD], well below the AES-GCM random-nonce bound), whichever first.
4. Decryption: look up `dek_id` → in-memory cache, else `dek()` from the backend → `unwrap` → cache (LRU, `dek_cache.max_entries` default 10 000, `dek_cache.ttl` default 5 min [SD]).
5. Wrapped DEK retention: `expires_at = created_at + max_age + caps.max_timeout + max(caps.max_dedup_window, caps.max_result_retention) + 1 d` [SD] — longer than any payload that could reference it.

**`static` provider**: master keys from `crypto.payload_encryption.static.keys_env|keys_file`:
```json
{"keys":[{"id":"pk-2026-12","status":"active","key":"<base64 32 bytes>"},
         {"id":"pk-2026-06","status":"decrypt_only","key":"…"}]}
```
DEKs are random 32-byte keys wrapped with the active master key using AES-256-GCM (AAD = `dek_id`). `decrypt_only` master keys unwrap old DEKs. Rotation: add new active, keep old as decrypt_only until all wrapped DEKs referencing it expired.

**`aws-kms` provider**:
```yaml
crypto:
  payload_encryption:
    provider: aws-kms
    aws_kms:
      key_id: arn:aws:kms:eu-west-1:123456789012:key/…      # or alias/…
      region: eu-west-1
      dek_scope: tenant_op          # cluster | tenant | tenant_op   [SD default tenant_op]
      tenant_keys:                  # optional per-tenant master keys (crypto-shredding)
        acme: arn:aws:kms:…:key/…
    dek_rotation: { max_age: 1h, max_uses: 16777216 }   # provider-independent (§7.4)
    dek_cache: { max_entries: 10000, ttl: 5m }
```
- `new_dek` → `GenerateDataKey(KeyId, KeySpec=AES_256, EncryptionContext)`; `unwrap` → `Decrypt(CiphertextBlob, EncryptionContext, KeyId)`. The encryption context is stored with the wrapped DEK: `{ "ostrel:cluster": <cluster>, "ostrel:tenant": <tenant or "-">, "ostrel:op": <op or "*"> }` per `dek_scope`. With `tenant_op` (default), CloudTrail shows key usage per tenant and op; KMS calls ≈ one `GenerateDataKey` per node per (tenant, op) per rotation period plus one `Decrypt` per node per DEK seen — never per message.
- Credentials: AWS default chain (EKS Pod Identity or IRSA); no static AWS keys.
- **Per-tenant master keys** (`tenant_keys`) enable crypto-shredding: disabling/scheduling deletion of a tenant's KMS key makes all its stored payloads unreadable. Calls that then need those payloads fail with `INTERNAL` (detail_code `KEY_UNAVAILABLE`). `config check` rejects `tenant_keys` unless `dek_scope` is `tenant` or `tenant_op`. Because nodes cache plaintext DEKs, shredding takes full effect only after the cached DEKs age out: bounded by `dek_cache.ttl` (default 5 min) for decryption and `dek_rotation.max_age` for encryption with an existing DEK; to make it immediate, nodes re-validate each cached DEK of a tenant-keyed scope with KMS (`Decrypt`) at most every `dek_cache.ttl` and drop it on failure [SD].
- KMS's automatic master-key rotation is transparent.
- Future providers (GCP KMS, Azure Key Vault, Vault Transit) implement the same trait.

### 27.4 Size limits

`max_request_bytes` / `max_response_bytes` (global default 1 MiB, per-op override, capped). Measured on the protobuf encoding before encryption. Larger requests → `REJECTED/PAYLOAD_TOO_LARGE` at the edge before any backend write; larger responses → `RESPONDER_FAILED/PAYLOAD_TOO_LARGE`. No large-blob offload (store blobs in object storage and pass URLs).

### 27.5 Retention minimization

- Request payloads (the call's init blob, shared by all attempts and broadcast branches): deleted when the call becomes terminal, because retries, redeliveries and later branches need them until then. (Queue entries hold no payload copies.) Admin inspection of a request payload is therefore possible only while the call is non-terminal [SD].
- Stream items: trimmed once read past; channels deleted shortly after completion.
- Results: kept for `result_retention` and, for idempotent ops with cached results, until the dedup record expires.
- Forwarded tokens and forward blobs: deleted when the call becomes terminal.
- Call records (metadata, outcome, no payloads) MAY be retained longer for the UI: `expires_at` covers that via `result_retention`; payload fields are deleted at their own earlier times [SD].

---

## 28. Observability

### 28.1 Tracing (OpenTelemetry, W3C Trace Context)

- **Propagation**: SDKs inject `traceparent`, `tracestate` and `baggage` from the current OpenTelemetry context into `CallHeader.trace` (gRPC) / HTTP headers. Ostrel stores the call's trace context in the call record and passes the **attempt span** context to responders in `Invocation.trace`; the responder SDK starts the handler span as its child. Baggage is propagated unchanged.
- **Spans** (names and kinds are normative):

| Span | Emitted by | Kind | Parent |
|---|---|---|---|
| `ostrel.call {op}` (caller side) | caller SDK | CLIENT | caller's current span |
| `ostrel.admit {op}` | node receiving the call | SERVER | caller SDK span |
| `ostrel.call {op}` (Ostrel call span) | node performing the call's terminal transition | INTERNAL | caller SDK span |
| `ostrel.attempt {op}` | node performing the attempt's end transition | PRODUCER | Ostrel call span |
| `ostrel.handle {op}` | responder SDK | CONSUMER | attempt span |

- Because a call can span many nodes and hours, Ostrel's call and attempt spans are **emitted at their end** by whichever node ends them, with span ids pre-allocated at admission/dispatch and stored in the call record, and with explicit start/end timestamps (backend time). Children can therefore reference parents before they are exported.
- **Retries/redeliveries** are sibling attempt spans under the call span. **Attached duplicates** (dedup) get their own `ostrel.admit` span with a **span link** to the original call span. Re-attaches likewise link.
- Span events on the call span: `cancel_requested{reason}`, `deadline_reached`, `retry_scheduled{delay}`, `redelivered`.
- Attributes: `rpc.system = "ostrel"`, `rpc.service`, `rpc.method`, `ostrel.op`, `ostrel.call_id`, `ostrel.attempt`, `ostrel.group`, `ostrel.exchange_pattern`, `ostrel.outcome`, `ostrel.executed`, `ostrel.client_id`, `ostrel.tenant` (if `logs.include_tenant`), and user attributes listed in `observability.trace_user_attributes` as `ostrel.user.<name>`. Never payloads or tokens.
- Sampling: parent-based; root spans sampled at `otlp.sample_ratio`. Export via OTLP (gRPC or HTTP).

### 28.2 Logs

- Structured JSON lines to stdout (`--log-format text` for dev).
- Standard fields: `ts`, `level`, `target`, `msg`, `node_id`, and when in call context: `trace_id`, `span_id`, `call_id`, `op`, `group`, `attempt`, `client_id`, `tenant` (if `logs.include_tenant`), `outcome`; user attributes only those in `log_user_attributes`.
- Payloads are never logged, except when the op sets `log_payloads: true` **and** the log level is DEBUG: then request/response payloads are logged as JSON, truncated to 4 KiB [SD], after decryption. Tokens are never logged.

### 28.3 Metrics (Prometheus/OpenMetrics on the ops port)

Call metrics use **only** the labels `op`, `group`, `exchange_pattern`, `outcome`, `node` (subset as listed). A few auxiliary metrics additionally use small, fixed technical enums (`direction`, `result`, `quota` name from config/contracts) and infrastructure metrics use bounded technical labels (`listener`, `kind`, `method`, `surface`, `reason`) — these go beyond the label set named in L130 and need product sign-off (§33.2); if refused, drop those labels. No metric ever carries `trace_id`, `span_id`, `call_id`, client ids, user attributes or tenants. Exemplars (trace ids attached to histogram samples) are optional and off by default (`observability.metrics.exemplars`).

| Metric | Type | Labels |
|---|---|---|
| `ostrel_calls_total` | counter | op, exchange_pattern, outcome, node |
| `ostrel_call_duration_seconds` | histogram | op, outcome, node |
| `ostrel_admission_duration_seconds` | histogram | op, node |
| `ostrel_attempts_total` | counter | op, group, outcome, node |
| `ostrel_redeliveries_total` | counter | op, group, node |
| `ostrel_retries_total` | counter | op, outcome, node |
| `ostrel_calls_in_flight` | gauge (from backend, sampled by one node at a time [SD]) | op |
| `ostrel_queue_depth` | gauge | op, group |
| `ostrel_registrations` | gauge | op, group |
| `ostrel_responder_free_credits` | gauge | op, group |
| `ostrel_stream_items_total` | counter | op, direction (`up`/`down`), node |
| `ostrel_dedup_total` | counter | op, result (`new`, `attached`, `conflict`, `cached`, `expired`), node |
| `ostrel_throttled_total` | counter | op, quota, node |
| `ostrel_deprecated_calls_total` | counter | op, node |
| `ostrel_connections` | gauge | listener, node |
| `ostrel_sessions` | gauge | node |
| `ostrel_auth_failures_total` | counter | surface, reason, node |
| `ostrel_backend_requests_seconds` | histogram | method, node |
| `ostrel_backend_errors_total` | counter | method, kind, node |
| `ostrel_reaper_claims_total` | counter | kind, node |
| `ostrel_registry_invalid_ops` | gauge | node |
| `ostrel_kms_requests_total` | counter | operation, outcome, node |
| `ostrel_build_info` | gauge | version, protocol, node |

`op` and `group` are bounded by registered contracts/groups; operators with very many groups can disable the `group` label via config `observability.metrics.group_label: false` [SD].

### 28.4 Audit log

- Events: `contract.pushed`, `contract.pushed_forced`, `contract.deleted`, `contract.ownership_denied`, `call.cancelled` (any surface; with actor, reason), `call.bulk_cancelled` (filter, count), `registration.force_removed`, `payload.viewed`, `control.login`, `control.denied` (role check failures), `node.started` (version, config hash), `crypto.dek_created` (dek_id, scope; no key material).
- Record: `{id, ts, actor: {surface, subject, client_id, ip}, action, target, details, outcome, trace_id}`.
- Sinks: a log line with `target = "ostrel::audit"` (always) and the backend (`append_audit`, if `audit.store_in_backend`) with `audit.retention`.

### 28.5 Health

§6.3.

---

## 29. Control plane

All control-plane surfaces are served on the control port, authenticated with Control auth (§25.4), authorized by roles.

### 29.1 Admin API (REST, JSON)

Base path `/api/v1`. Cursor pagination (`?cursor=…&limit=…`, limit ≤ 500, default 50). Errors are problem+json.

| Method & path | Role | Description |
|---|---|---|
| `GET /me` | viewer | identity, roles |
| `GET /contracts` | viewer | contracts with latest revision, ops count, deprecated flags |
| `GET /contracts/{pkg}` | viewer | latest revision details, ops, rendered `.proto` text (regenerated from descriptors) |
| `GET /contracts/{pkg}/revisions` | viewer | revision history (number, hash, pushed_by, at, forced) |
| `GET /contracts/{pkg}/revisions/{n}` | viewer | revision detail |
| `GET /contracts/{pkg}/revisions/{n}/diff?against={m}` | viewer | structural diff + breaking-change report |
| `POST /contracts:check` | viewer + ownership | dry-run (§9.5) |
| `POST /contracts:push` | ownership (`force` requires admin) | push (§9.5) |
| `DELETE /contracts/{pkg}` | admin | delete (§9.10) |
| `GET /ops` | viewer | all ops: pattern, dispatch, delivery, validity, members summary |
| `GET /ops/{op}` | viewer | **effective policy with source layer per field**, validity, expose, live groups/registrations |
| `GET /registrations?op=&group=&node=` | viewer | registrations: group, ops, capacity, credits, labels, SDK, node, lease |
| `DELETE /registrations/{reg_id}` | operator | force-deregister (the owning session learns via `HeartbeatAck` `live=false`) |
| `GET /calls?op=&state=&tenant=&client_id=&since=` | viewer | call summaries |
| `GET /calls/{id}` | viewer | full record: attempts timeline, branches, progress, outcome (no payloads) |
| `GET /calls/{id}/payload?part=request\|result` | admin + op `inspectable` | decrypted payload as JSON; audited (`payload.viewed`) |
| `POST /calls/{id}:cancel` | operator | cancel with reason |
| `POST /calls:cancel` | operator | bulk cancel by filter `{op?, client_id?, tenant?, state?}`; returns count; audited |
| `GET /dedup?op=&scope=&key=` | operator | dedup record (no payload) |
| `GET /clients` | viewer | client registry (ids, labels, methods; never secrets/hashes) |
| `GET /nodes` | viewer | nodes, versions, health, connections, sessions |
| `GET /listeners` | viewer | listeners, labels, auth requirements |
| `GET /config` | admin | effective config, secrets redacted, config hash |
| `GET /audit?action=&since=` | admin | audit events |

### 29.2 UI

- Server-rendered with `askama` templates and `htmx` (embedded asset), served at `/ui/` on the control port. No SPA, no external assets, no Node build step. Live views refresh via htmx polling (2 s) [SD].
- Pages: **Overview** (nodes, live counts), **Contracts** (list, revision history, `.proto` view, diff, check form with descriptor upload), **Ops** (effective policy with per-field source badges `builtin/cluster/service/op/group_override`, validity, expose, members), **Registrations** (groups, leases, credits, instance labels, SDK versions), **Calls** (filters, detail with attempt timeline, progress, cancel button for operators), **Dedup lookup**, **Clients**, **Nodes**, **Config** (read-only; changes happen via ConfigMap + restart), **Audit**.
- Payload viewing only for admins on `inspectable` ops, with explicit "reveal" action (audited).
- Accessibility: semantic HTML, keyboard navigable [SD].

### 29.3 Roles

| Capability | viewer | operator | admin |
|---|---|---|---|
| read contracts, ops, registrations, calls, nodes, clients, listeners | ✓ | ✓ | ✓ |
| check contracts (subject to ownership) | ✓ | ✓ | ✓ |
| push contracts | ownership rule | ownership rule | ✓ (any prefix, `force`) |
| cancel calls, bulk cancel, force-deregister, dedup lookup | | ✓ | ✓ |
| delete contracts, view config, audit, payloads (inspectable ops) | | | ✓ |

### 29.4 CLI (`ostrel ctl`)

`--server` (or `OSTREL_CONTROL_URL`), `--output table|json|yaml`, token from `ostrel ctl login` cache or `OSTREL_TOKEN`.

```
ostrel ctl login | logout | whoami
ostrel ctl contracts list | get <pkg> | revisions <pkg> | diff <pkg> <n> <m> | delete <pkg>
ostrel ctl ops list | get <op>
ostrel ctl registrations list [--op] [--group] | deregister <reg_id>
ostrel ctl calls list [--op] [--state] [--tenant] | get <call_id> | cancel <call_id> --reason … | cancel-bulk --op … --reason …
ostrel ctl dedup get --op … --scope … --key …
ostrel ctl nodes list
ostrel ctl config get
ostrel ctl audit list [--since 1h]
ostrel contract check|push …        # top-level (CI-friendly), uses the same API
```

### 29.5 MCP endpoint

- Transport: MCP Streamable HTTP at `/mcp` on the control port; auth per §25.4.
- Read-only tools (default): `list_contracts`, `get_contract`, `diff_revisions`, `check_contract`, `list_ops`, `get_op_policy`, `list_registrations`, `list_calls`, `get_call`, `get_dedup_record`, `list_nodes`, `get_config` (admin), `list_audit` (admin).
- Write tools only if `control.mcp.allow_writes: true` and caller has `operator`: `cancel_call`. Contract push and payload viewing are never exposed via MCP [SD].
- Tool results are JSON; descriptions explain fields so agents can use them.

---

## 30. SDKs & codegen

### 30.1 Architecture

Each SDK has two layers:
1. **Runtime** (`ostrel-sdk` crate, `io.ostrel:ostrel-sdk`, `@ostrel/sdk`, `ostrel` PyPI): connection management to a gRPC listener (one HTTP/2 connection pool; one `Invoke` stream per call; one `Session` per process when serving), client auth and token refresh, transparent re-attach, Session protocol (registrations, credits, heartbeats, resume, re-auth, drain), stream credit management, tracing propagation, capability negotiation.
2. **Generated stubs** (from `protoc-gen-ostrel`): a typed **client** per service and a **handler interface** per service, typed declared-error unions per op, and the embedded canonical descriptor set.

### 30.2 Configuration (all SDKs)

| Setting | Env var | Default |
|---|---|---|
| endpoint | `OSTREL_ENDPOINT` | — (required), e.g. `http://ostrel.ostrel.svc:7700` |
| token endpoint | `OSTREL_TOKEN_ENDPOINT` | `<endpoint>/oauth2/token` |
| auth method | `OSTREL_AUTH` | `federation` if the assertion file exists, else error |
| federation assertion file | `OSTREL_CLIENT_ASSERTION_FILE` | `/var/run/secrets/ostrel/token` |
| client id | `OSTREL_CLIENT_ID` | optional for federation |
| client secret | `OSTREL_CLIENT_SECRET` | for `client_secret` |
| private key | `OSTREL_PRIVATE_KEY_FILE` (+ `OSTREL_KEY_ID`) | for `private_key_jwt` |
| TLS | `OSTREL_TLS_CA_FILE` | system roots / plaintext inside the mesh |

Programmatic configuration overrides env vars.

### 30.3 Token management

Fetch a token at startup; refresh at 2/3 of its lifetime (federation: re-read the projected token file each time); push `ReAuth` on open Sessions after refresh; on `UNAUTHENTICATED` from an RPC start, refresh once and retry the RPC start once.

### 30.4 Reliability behaviour

- Reconnect with exponential backoff (100 ms → 10 s, full jitter).
- **Unary calls**: if the `Invoke` stream breaks (or `Moved` is received) after `Accepted`, the SDK attaches (`Attach`) on a new stream with the same call_id and the remaining time to the original deadline, transparently to the application. If it breaks before `Accepted`: resubmit only if the call has an idempotency key (field or SDK-generated header key) — the resubmission attaches via dedup; otherwise surface an `UNAVAILABLE`-class error (`executed` unknown) [SD].
- **Streams**: no transparent recovery; surface `STREAM_INTERRUPTED`.
- **Sessions**: reconnect and resume (§18.2); keep running in-flight unary handlers; abort streaming handlers; re-send pending results (`ResultAck{retry:true}` handling).
- The SDK never retries calls on its own beyond the above; retries are Ostrel's job (policy-driven).

### 30.5 Caller API (normative shape; idiomatic per language)

Rust:
```rust
let ostrel = ostrel_sdk::Client::from_env().await?;
let orders = OrdersClient::new(&ostrel);

// request-response
let res: Result<CreateOrderResponse, CallError<CreateError>> = orders
    .create(req)
    .on_behalf_of(user_jwt)
    .timeout(Duration::from_secs(10))          // tighten only
    .metadata("x-ostrel-meta-region", "eu")
    .await;
match res {
    Ok(r) => …,
    Err(CallError::App(CreateError::InsufficientStock(e))) => …,   // declared, typed
    Err(CallError::Ostrel(o)) => match o.code { OutcomeCode::DeadlineExceeded => …, _ => … },
}

// long call with handle
let h = orders.export(req).start().await?;        // returns after Accepted
println!("{}", h.call_id());
let r = h.result().await;                          // or h.cancel("user aborted").await, h.detach()
let h2 = ostrel.attach::<ExportResponse>(call_id).await?;

// broadcast
let mut branches = quotes.quote_all(req).branches().await?;   // Stream<Item = BranchResult<QuoteResponse, QuoteError>>
let all = quotes.quote_all(req).collect().await?;             // Collected { outcome, branches: Vec<…> }

// request-stream
let mut s = orders.watch(req).await?;              // impl Stream<Item = Result<OrderEvent, _>>; credits granted as consumed
// stream-request / channel
let (tx, rx) = orders.sync().open().await?;        // tx: Sink<Item>; rx: Stream / final response future
```

Java 21+: blocking API on virtual threads plus `CompletableFuture` variants (`createAsync`); streams as `Iterator`/`Stream` with blocking pulls; typed errors as sealed interfaces with records; `CallException` carrying the `Outcome`. No reactive framework dependency.

TypeScript (Node 20+): `await orders.create(req, { onBehalfOf, timeoutMs })`; returns a discriminated union or throws `OstrelCallError` [SD: returns `Result`-like union by default, `throwOnError` option]; streams as `AsyncIterable`; `start()` returns a `CallHandle`.

Python 3.10+: asyncio API (`await orders.create(req, on_behalf_of=…)`), async iterators for streams, typed errors as exception subclasses per declared error; a thin sync wrapper (`ostrel.sync`) running an event loop in a background thread.

### 30.6 Generated client stubs

- One method per op; request-response methods return the typed response or `CallError<OpError>` where `OpError` is the union of declared errors.
- **Idempotency**: for `key_field` ops, the stub validates the field is present/non-empty before sending (local `INVALID_ARGUMENT` otherwise). For `key_header` ops with `AT_LEAST_ONCE`, the stub requires either an explicit `.idempotency_key(..)` or auto-generates a UUIDv4 per logical call (reused on SDK resubmission).
- `TARGETED` ops expose `.target_group(..)` (omitted when the op's policy defines `target`).
- Deprecated ops are annotated (`#[deprecated]`, `@Deprecated`, JSDoc `@deprecated`, `warnings.warn`).
- Each generated module embeds the canonical descriptor set and its hash (§9.2) for responder registration, and declares its required runtime version range; the runtime checks it at load/startup and fails fast on mismatch.

### 30.7 Responder API

Rust:
```rust
struct MyOrders { db: Db }

#[async_trait]
impl OrdersHandler for MyOrders {
    async fn create(&self, ctx: Ctx, req: CreateOrderRequest) -> Result<CreateOrderResponse, CreateError> {
        // ctx.call_id(), ctx.attempt(), ctx.idempotency_key(), ctx.deadline(),
        // ctx.client(), ctx.user(), ctx.tenant(), ctx.metadata(), ctx.forwarded_token()
        if self.db.exists(&req.order_id).await? { return Err(CreateError::OrderAlreadyExists(..)); }
        …
    }
    async fn export(&self, ctx: Ctx, req: ExportRequest) -> Result<ExportResponse, ExportError> {
        for (i, chunk) in work.enumerate() {
            if ctx.is_cancelled() { return Err(ctx.cancelled_error()); }   // reports CANCELLED
            ctx.progress(Some(pct(i)), "exporting");                       // counts for progress_interval
            …
        }
    }
    async fn watch(&self, ctx: Ctx, req: WatchRequest, out: Sender<OrderEvent>) -> Result<(), WatchError> {
        while let Some(ev) = feed.next().await { out.send(ev).await?; }    // send awaits credits
        Ok(())
    }
}

ostrel.serve(MyOrders { db })
    .group("billing")
    .only(&[Orders::CREATE, Orders::EXPORT])     // optional subset
    .capacity(8)
    .drain_timeout(Duration::from_secs(60))
    .label("zone", "eu-west-1a")
    .run().await?;
```

- Errors: returning a declared error → `APP_ERROR`; `.retryable()` on the error value marks it retryable; panics/exceptions/undeclared errors → `RESPONDER_FAILED` (stack trace logged locally, sanitized detail sent).
- Cancellation: `ctx.cancelled()` (future/token/`CancellationToken`/`AbortSignal`/`asyncio.Event`) fires on `CancelInvocation`, `StreamEnd`, deadline, or `GONE`.
- Heartbeats are automatic; `ctx.progress` is explicit.
- Java handlers run on virtual threads; TS handlers are async functions; Python handlers are coroutines.

### 30.8 Codegen plugin (`protoc-gen-ostrel`)

- Invocation: `ostrel` binary via symlink `protoc-gen-ostrel` (§5.1). Usable from `protoc` (`--ostrel_out=lang=java:gen/`) and `buf generate` (plugin `local: protoc-gen-ostrel`, `opt: [lang=ts]`).
- Parameters: `lang=rust|java|ts|python` (required); `rust_messages_path=crate::pb` (Rust: where prost types live); `java_package` override; `ts_import_extension=.js|none`; `python_package`.
- Message types are generated by each language's standard generator, which the user runs alongside: Rust `prost` (prost-build), Java `protobuf-java`, TypeScript `@bufbuild/protobuf` (protobuf-es v2) [SD], Python official `protobuf` (+ `.pyi`). Ostrel stubs import those types.
- Rust users may alternatively generate stubs in `build.rs` via the `ostrel-codegen` library hooked into `prost_build::Config::service_generator`.
- Output per service: client stub, handler interface/trait, declared error unions, op constants, embedded descriptor set + hash, runtime version requirement.
- The plugin computes the canonical descriptor set from `CodeGeneratorRequest.proto_file` (source info stripped, json_name normalized) exactly as the registry does (§9.2).

### 30.9 Versioning & compatibility

- Ostrel binary and all SDKs share one semver version line.
- Gateway protocol: `ostrel.gateway.v1`; only compatible changes within v1; a breaking change introduces `ostrel.gateway.v2` served side by side during a deprecation period.
- **Capability negotiation**: `Hello.capabilities` / `Welcome.capabilities`, and the `ostrel-sdk` / `ostrel-capabilities` metadata headers on every RPC (§23.1), list optional features; a feature is used only if both sides list it. v1 capability names: `resume`, `progress`, `broadcast`, `streams`, `stream_bytes_credits`, `cancel_by_key`, `moved`, `attach`. Older SDKs keep working without newer features.
- **Support window**: an Ostrel release with minor `M` (same major) treats SDK minors `≥ M−4` as `SUPPORTED`; `M−6 ≤ minor < M−4` as `DEPRECATED` (works, `Welcome.sdk_status = DEPRECATED`, logged, shown in UI) [SD tiering]; older as unsupported → rejected with `REJECTED/SDK_UNSUPPORTED`. SDK versions per client are visible in the Control plane (registrations list, nodes' connection stats).
- Generated code declares its required runtime range and fails fast on mismatch.

### 30.10 Test kits

- Rust: `ostrel-testkit` starts an in-process node with the in-memory backend (`ostrel dev` equivalent), permissive auth, and a manual clock option; helpers to register handlers and assert calls.
- Java/TS/Python: test kits start the `ostrel` container (`ostrel dev`) via Testcontainers (or a local binary if `OSTREL_BIN` is set), push contracts from the generated descriptor sets, and expose a configured client.

---

## 31. Milestones & acceptance criteria

Each milestone ends with: all tests green, docs updated, an end-to-end demo script in `examples/`.

### M1 — Core loop (Rust only)
Scope: config system & `config check`; registry (push/check, revisions, options parsing, semantic rules, breaking checks, ownership, servability) and `ostrel contract`; in-memory and Redis backends with the conformance suite (subset relevant to M1); gRPC edge: `Invoke`/`Attach`/`Cancel`/`GetCall`/`Session` for request-response, unicast, at-most-once; outcomes; deadlines; cancel (all forms); re-attach; reapers & sweepers; Client auth (token endpoint, federation, client_secret, signing keys); CEL engine, `authz.call/serve/cancel`; Rust SDK runtime + Rust codegen; `ostrel dev`; probes, logs, basic metrics, tracing propagation.
Acceptance: (1) a Rust caller calls a Rust responder through 3 nodes on Redis; (2) killing the caller's node mid-call (30 min op with fake clock / 2 min real) → result still delivered via re-attach; (3) killing the responder's node → responder resumes, result delivered; (4) killing the responder process → `RESPONDER_LOST` within `lease_ttl` + reaper interval; (5) cancel before claim yields `executed: NO`; (6) conformance suite passes on both backends; (7) a breaking contract push is rejected.

### M2 — Reliability semantics
Scope: `AT_LEAST_ONCE` + redelivery; idempotency & dedup (all §14 rules); retries & backoff & safety rules; attempt timeouts; broadcast + collect policies; quotas (rate, concurrency, exact & local); responder capacity & `group_max_in_flight`; `OVERLOADED`; `wait_for_responder` (both modes); `progress_interval`.
Acceptance: chaos tests (random node/responder kills, notification drops) show: no lost ALO calls before deadline; duplicates with the same key never start a second execution while the first is in flight (with `stop_grace` unset; with it set, only after `stop_grace`); quotas exact under concurrency (±0 for exact mode); collect policies correct.

### M3 — Streaming & polyglot SDKs
Scope: request-stream, stream-request, channel with credits, idle timeouts, half-close, interruption; Java, TypeScript, Python runtimes + codegen + test kits; capability negotiation & support window hardened (mixed-version test matrix).
Acceptance: a slow consumer bounds backend memory to the window; cross-language matrix (each SDK as caller × each SDK as responder) passes for all patterns; mixed SDK versions interoperate.

### M4 — External edge & users
Scope: HTTP+SSE listener (request-response, broadcast, request-stream, async calls, call resources, problem+json, JSON transcoding); User auth (issuers, JWKS cache, attribute mappings); tenancy; visibility labels & servability; custom metadata; CORS option.
Acceptance: the same op callable via gRPC and HTTP with identical dedup behaviour (equal request hashes); public listener without client auth works with user tokens; ops not exposed are 404.

### M5 — Control plane & security
Scope: Admin API, UI, CLI, MCP with Control auth & roles; payload encryption (static, then aws-kms) with DEK lifecycle; audit log; `private_key_jwt`; payload inspection; full metrics set.
Acceptance: UI shows effective policy sources; payload view audited; KMS calls per node bounded by DEK rotation (verified with a KMS mock); disabling a tenant key makes only that tenant's payloads unreadable, within the bound stated in §27.3 (`dek_cache.ttl`).

---

## 32. Security considerations

| Threat | Mitigation |
|---|---|
| Rogue process registers as responder to steal calls | `authz.serve` (default deny); client auth required on Sessions; group in rule context. |
| Cross-tenant data leak via dedup or attach | Dedup and attach/cancel scoped by computed scope (tenant/principal); keys hashed; conflicts report only call_id. |
| Token replay | Short-lived access tokens (15 min), audience binding, projected k8s tokens with `audience: ostrel`, `jti` checks for private_key_jwt. |
| Stolen client token after client disabled | Registry check on every validation (effective after restart). |
| Algorithm confusion | `none`/HMAC rejected; per-issuer allowed algorithms. |
| SSRF via JWKS URLs | Only URLs from the config file/registry are fetched; no URLs from tokens. |
| CEL denial of service | Expression length limits, cost budgets, evaluation timeouts; expressions only from config and owned contracts. |
| Payload bombs | Size limits at the edge, JSON depth limit, protobuf recursion limit (100 [SD]), max metadata. |
| Sensitive data at rest | Optional AES-256-GCM envelope encryption with KMS; retention minimization; `noeviction` Redis; TLS to Redis recommended (warning otherwise). |
| Sensitive data in telemetry | No payloads/tokens in logs/traces/metrics by default; opt-ins explicit and per op. |
| Control plane exposure | Separate port, internal-only Service, OIDC + roles, audit log, CSRF protection, MCP writes off by default. |
| Secrets in config | Only `*_env`/`*_file` references; `config check` rejects inline secrets. |
| Header injection to responders | Metadata allow-list by prefix; reserved names stripped. |
| Responder spoofing results for other attempts | Results accepted only for attempts assigned to the session's registrations (or resumed by the same client_id) [SD]. |

---

## 33. Index of spec defaults and open items

### 33.1 Notable spec defaults ([SD])

- Ports 7700/7710/7790/9090; drain 30 s; stream drain grace 5 s.
- ID formats: `c_`/`r_`/`n_`/`d_` + UUIDv7.
- Op Policy defaults: timeout 30 s; dedup window 1 h; `max_cached_result_bytes` 256 KiB; `max_redeliveries` 3; backoff 200 ms ×2 → 10 s FULL; stream window 64 items / 1 MiB; `max_item_bytes` 1 MiB; idle timeout 5 m; `result_retention` 15 m.
- Caps (§7.4) values.
- Additional outcomes `UNAVAILABLE` and `INTERNAL`; `RetryOn.ATTEMPT_TIMEOUT`; detail codes.
- `DISPATCH_CHANGED` treated as breaking; stricter field-type rule than buf.
- Service-level defaults layer `(ostrel.service_defaults)`.
- Collect `ALL` satisfied only if all branches `OK`; `QUORUM` early exit.
- AMO waiting in node memory backed by a `WAIT` expiry for node death; ALO `ANY` waiting via an unassigned queue; `claim_grace` 5 s.
- Redis queues as sorted sets + per-invocation hashes (lease tracking lives in call records); stream channels as Redis Streams; Redis Cluster unsupported in v1; `noeviction` required.
- HTTP: 422 for APP_ERROR, 409 for CANCELLED, 502 for INCOMPLETE, auto-async after `max_sync_wait`.
- `stop_grace` optional and unset by default (strict L32/L33); `Dispatch` watchdog `dispatch_grace` 5 s; ALO waits re-checked every 2 s; application `Keepalive` frames every 30 s; `progress_interval ≥ 5 s`.
- Default dedup scope is per end user (issuer-qualified) when a user identity exists, then tenant, then client; scope expressions cannot reference `request`. Attach/get/cancel are also allowed for the creating client (so expired user tokens never block re-attach).
- Non-current attempts keep running after a retry and may still win; a call with a pending outcome completes only when its last stopping attempt ends.
- Redeliveries wait in the backend until the call deadline.
- Broadcast calls never return a bare `DEADLINE_EXCEEDED`; the deadline decides `OK`/`INCOMPLETE`; `decided_outcome` makes the call "finished" for cancel/attach/dedup before cleanup ends.
- ALO `PREFERRED` waits use the unassigned queue restricted to the preferred groups.
- Revision fallback to the latest revision of the same contract if a snapshotted revision was pruned.
- `admit` / `claim_invocations` idempotent by `call_id` / `claim_id`; `UNAVAILABLE` only when the backend provably did not execute admission, otherwise `INTERNAL/BACKEND_AMBIGUOUS`.
- Group concurrency tracked per attempt (sorted set scored by lease expiry); limits resolved per group from a map in the PolicySnapshot.
- Registrations cover ops of exactly one contract.
- KMS `dek_scope: tenant_op` default; DEK rotation 1 h / 2^24 uses.
- SDK support tiers (SUPPORTED/DEPRECATED/unsupported); TS returns union by default.
- Attach authorization by scope equality; attachments are node-local (no backend record).
- Caller disconnect on a stream = detach (per L67); the stream then ends by idle timeout.
- Concurrency slots not taken by dedup attaches; rate quota consumed by every admission.
- MCP: read-only by default, never payloads or pushes.

### 33.2 Open items (need product decisions before or during implementation)

1. **Performance targets** (proposal, non-binding): ≤ 5 ms p99 added latency per unary call in-cluster with Redis; ≥ 5 000 unary calls/s per 2-vCPU node; ≥ 20 000 concurrent connections per node.
2. **Redis Cluster** support and the sharding scheme (tenant hash tags).
3. **Multi-region / multi-cluster**: out of scope for v1; confirm.
4. **Licensing** of Ostrel and dependency policy (e.g. Redis license vs. Valkey support).
5. **Protobuf extension numbers** registration (§8.3).
6. Whether `ALL` collect should mean "all finished" rather than "all OK".
7. Hot reload of the client registry file (currently restart).
8. Config overrides from the UI (deferred).
9. **`UNAVAILABLE` in the AT_MOST_ONCE retry-safe set** (extends L36; only proven-not-executed cases).
10. **Stream caller disconnect**: keep L67 (detach, ends by idle timeout) or treat as immediate cancel to free resources sooner.
11. **Extra metric labels** beyond L130's set (`direction`, `result`, `quota`, and infrastructure labels).
12. `ATTEMPT_TIMEOUT` retry value and attempt-level `DEADLINE_EXCEEDED` semantics (added by this spec).
13. **`stop_grace`** (§11.11): whether to allow (and recommend) a time bound after which a stopping attempt is treated as gone, releasing the dedup record while a non-pre-emptible handler may still run (deviates from L32/L33 when set; default unset).
14. Attach/cancel authorization by **creating client** in addition to scope (needed for re-attach of long user calls whose user token expired).
15. Call-level outcome `CANCELLED` for an explicitly cancelled **broadcast** (L54 names only `OK`/`INCOMPLETE`); alternative: `INCOMPLETE` with cancelled branches.

---

## Appendix A — Protobuf files

### A.1 `ostrel/options.proto`

```proto
syntax = "proto3";
package ostrel;

import "google/protobuf/descriptor.proto";

option java_package = "io.ostrel.options";
option go_package = "ostrel.io/gen/ostrel/options";

extend google.protobuf.MethodOptions  { OpOptions op = 50100; }
extend google.protobuf.ServiceOptions { OpOptions service_defaults = 50101; }

enum Dispatch { DISPATCH_UNSPECIFIED = 0; UNICAST = 1; BROADCAST = 2; }
enum Delivery { DELIVERY_UNSPECIFIED = 0; AT_MOST_ONCE = 1; AT_LEAST_ONCE = 2; }
enum JsonUnknownFields { JSON_UNKNOWN_FIELDS_UNSPECIFIED = 0; REJECT = 1; IGNORE = 2; }

message OpOptions {
  Dispatch dispatch = 1;
  Delivery delivery = 2;
  optional string timeout = 3;
  optional string attempt_timeout = 4;
  optional string wait_for_responder = 5;
  Idempotency idempotency = 6;
  Retry retry = 7;
  optional uint32 max_redeliveries = 8;
  repeated string errors = 9;
  Authz authz = 10;
  repeated string expose = 11;
  GroupSelection group_selection = 12;
  Collect collect = 13;
  StreamOptions stream = 14;
  optional string progress_interval = 15;
  repeated Quota quotas = 16;
  optional uint64 max_request_bytes = 17;
  optional uint64 max_response_bytes = 18;
  optional uint32 group_max_in_flight = 19;
  optional string result_retention = 20;
  optional bool encrypt_payloads = 21;
  optional bool inspectable = 22;
  optional bool log_payloads = 23;
  JsonUnknownFields json_unknown_fields = 24;
  optional bool forward_token = 25;
}

message Idempotency {
  oneof source {
    string key_field = 1;
    bool key_header = 2;
  }
  optional string window = 3;
  optional string scope = 4;
  optional uint64 max_cached_result_bytes = 5;
}

message Retry {
  optional uint32 max_attempts = 1;
  Backoff backoff = 2;
  repeated RetryOn retry_on = 3;
  optional bool prefer_different_responder = 4;
}

message Backoff {
  optional string initial = 1;
  optional double multiplier = 2;
  optional string max = 3;
  Jitter jitter = 4;
}

enum Jitter { JITTER_UNSPECIFIED = 0; NONE = 1; FULL = 2; EQUAL = 3; }

enum RetryOn {
  RETRY_ON_UNSPECIFIED = 0;
  NO_RESPONDERS = 1;
  THROTTLED = 2;
  OVERLOADED = 3;
  APP_ERROR_RETRYABLE = 4;
  UNAVAILABLE = 5;
  RESPONDER_LOST = 6;
  RESPONDER_FAILED = 7;
  ATTEMPT_TIMEOUT = 8;
}

message Authz {
  optional string call = 1;
  optional string serve = 2;
  optional string cancel = 3;
}

message GroupSelection {
  enum Mode { MODE_UNSPECIFIED = 0; ANY = 1; PREFERRED = 2; TARGETED = 3; }
  Mode mode = 1;
  repeated string preferred = 2;
  optional string target = 3;
}

message Collect {
  enum Policy { POLICY_UNSPECIFIED = 0; ALL = 1; FIRST_OK = 2; QUORUM = 3; }
  Policy policy = 1;
  optional uint32 quorum = 2;
}

message StreamOptions {
  optional uint32 window_items = 1;
  optional uint64 window_bytes = 2;
  optional uint64 max_item_bytes = 3;
  optional uint64 max_items = 4;
  optional string idle_timeout = 5;
  optional bool validate_items = 6;
}

message Quota {
  enum Kind { KIND_UNSPECIFIED = 0; RATE = 1; CONCURRENCY = 2; }
  enum Mode { MODE_UNSPECIFIED = 0; EXACT = 1; LOCAL = 2; }
  string name = 1;
  Kind kind = 2;
  string key = 3;
  optional double rate_per_second = 4;
  optional uint32 burst = 5;
  optional uint32 max_in_flight = 6;
  Mode mode = 7;
}
```

Note: enum value names in proto3 share the package scope; the nested enums above avoid collisions (`GroupSelection.Mode.ANY` etc.). Top-level enum values (`UNICAST`, `AT_MOST_ONCE`, `REJECT`, `NONE`, `FULL`, `NO_RESPONDERS`, …) MUST remain unique across the `ostrel` package; the implementer MUST run `protoc`/`buf lint` on this file in CI.

### A.2 `ostrel/gateway/v1/gateway.proto`

See §23.2 (normative full text).

### A.3 Internal protos [SD]

`proto/ostrel/internal/v1/*.proto` (not a public contract): `CallRecordInit`, `PolicySnapshot` (fully resolved Op Policy as plain values: durations in ms, enums resolved), `ForwardBlob`, `StoredResult`, `AuditEvent`, `WrappedDek`. Their layout is an implementation detail but MUST be versioned (field-number discipline) because records outlive node versions during rolling upgrades.

---

## Appendix B — Example cluster config

```yaml
cluster:
  name: prod-eu

backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
    mode: sentinel
    sentinel: { master_name: ostrel, nodes: ["redis-sentinel-0:26379", "redis-sentinel-1:26379", "redis-sentinel-2:26379"] }
    tls: { enabled: true, ca_file: /etc/ostrel/redis-ca.pem }

listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
    require_client_auth: true
    serve_oauth: true
  - name: public
    kind: http
    bind: 0.0.0.0:7710
    expose: [public]
    require_client_auth: false
    accept_user_auth: true
    http: { max_sync_wait: 30s }

control:
  bind: 0.0.0.0:7790
  public_url: https://ostrel-control.internal.acme.com
  session: { cookie_key_env: OSTREL_COOKIE_KEY, ttl: 8h }
  mcp: { enabled: true, allow_writes: false }

responders:
  lease_ttl: 30s
  heartbeat_interval: 10s

defaults:
  op_policy:
    timeout: 30s
    idempotency: { window: 1h }
    retry: { max_attempts: 1 }
    stream: { window_items: 64, idle_timeout: 5m }

caps:
  max_timeout: 4h
  max_capacity_per_session: 256

groups:
  overrides:
    - ops: ["acme.orders.v1.*"]
      group: billing
      group_max_in_flight: 40

tenancy:
  tenant: 'has(user.tenant) ? user.tenant : ("tenant" in client.labels ? client.labels["tenant"] : "")'

auth:
  client:
    issuer: https://ostrel.internal.acme.com
    audience: ostrel-prod
    token_ttl: 15m
    signing_keys_env: OSTREL_SIGNING_KEYS
    federation:
      - name: k8s
        issuer: https://oidc.eks.eu-west-1.amazonaws.com/id/EXAMPLE
        audience: ostrel
        client_id: "claims.sub"
    clients_files: [/etc/ostrel/clients/*.yaml]
  user:
    issuers:
      - name: keycloak
        issuer: https://kc.acme.com/realms/main
        audiences: [ostrel-api]
        attributes:
          subject: "claims.sub"
          tenant: "claims['https://acme.com/tenant']"
          scopes: "claims.scope.split(' ')"
        required_attributes: [subject]
  control:
    issuers:
      - name: corp
        issuer: https://login.acme.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", email: "claims.email", groups: "claims.groups" }
      - name: github
        issuer: https://token.actions.githubusercontent.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", repository: "claims.repository" }
    roles:
      viewer: "has(control.subject)"
      operator: "has(control.groups) && 'ostrel-operators' in control.groups"
      admin: "has(control.groups) && 'ostrel-admins' in control.groups"
    ui: { issuer: corp, client_id: ostrel-ui, client_secret_env: OSTREL_UI_CLIENT_SECRET, scopes: [openid, email, groups], redirect_path: /ui/auth/callback }
    cli: { issuer: corp, client_id: ostrel-cli }
  authz:
    default_call: "false"
    default_serve: "false"

registry:
  ownership:
    - prefix: "acme.orders."
      allow: "has(control.repository) && control.repository == 'acme/orders-service'"

quotas:
  - name: tenant-rate
    ops: ["acme.*"]
    kind: rate
    key: "tenant"
    rate_per_second: 200
    burst: 400

crypto:
  payload_encryption:
    provider: aws-kms
    aws_kms:
      key_id: alias/ostrel-prod
      region: eu-west-1
      dek_scope: tenant_op

observability:
  otlp: { endpoint: http://otel-collector.observability:4317, protocol: grpc, sample_ratio: 0.1 }
```

---

## Appendix C — Kubernetes examples (illustrative)

Responder pod projected token (client federation):

```yaml
volumes:
  - name: ostrel-token
    projected:
      sources:
        - serviceAccountToken:
            path: token
            audience: ostrel
            expirationSeconds: 3600
containers:
  - name: worker
    env:
      - { name: OSTREL_ENDPOINT, value: "http://ostrel-internal.ostrel.svc:7700" }
    volumeMounts:
      - { name: ostrel-token, mountPath: /var/run/secrets/ostrel, readOnly: true }
```

Ostrel Deployment essentials: `args: ["serve", "--config", "/etc/ostrel/ostrel.yaml"]`; readiness `/readyz` and liveness `/livez` on 9090; `terminationGracePeriodSeconds: 40`; env from Secret for `OSTREL_SIGNING_KEYS`, `OSTREL_REDIS_URL`, `OSTREL_COOKIE_KEY`, `OSTREL_UI_CLIENT_SECRET`; migrate Job `args: ["migrate", "--config", …]` run before rollout.

---

## Appendix D — Redis key schema

§21.3 is the complete normative key list. Every key starts with `key_prefix`. Layout version for v1: `1`. `migrate` writes `meta:layout` and loads scripts; future layouts must provide forward migrations and keep nodes of layout N−1 working during a rollout or refuse to start with a clear message.

---

## Appendix E — State machines

### E.1 Call (unicast) / branch

| From | Event | To |
|---|---|---|
| — | `admit` | ADMITTED (+ `Dispatch` watchdog) |
| ADMITTED | no members & W>0 (AMO unicast, any broadcast) → `wait` | WAITING |
| ADMITTED / WAITING | `dispatch` (node, or `Dispatch`/`Wait` reaper) | QUEUED |
| ADMITTED / WAITING | pre-claim `NO_RESPONDERS`/`OVERLOADED` → §13.3 | BACKOFF (retry) or COMPLETED |
| WAITING | `Wait` expiry: members → dispatch; none & before wait_until → reschedule; else pre-claim outcome | QUEUED / WAITING / BACKOFF / COMPLETED |
| QUEUED | `claim` (current attempt, non-terminal only) | RUNNING |
| QUEUED | `Queue` expiry → §13.3 | BACKOFF or COMPLETED(OVERLOADED/NO_RESPONDERS) |
| RUNNING | `complete` winning `OK`/declared error | COMPLETED |
| RUNNING | current-attempt retryable error / failure → §13.3 | BACKOFF, or COMPLETED — but RUNNING with a pending outcome if another (stopping) attempt is still live (§11.10 step 4a) |
| RUNNING | `AttemptLease` expiry of the **current** attempt, ALO, redeliveries left | QUEUED (attempt+1, queue expiry = deadline) |
| any non-terminal | any end of a **non-current** attempt (other than a winning result) | unchanged, unless the branch has a pending outcome and no live attempt remains → COMPLETED (§11.10 step 5) |
| RUNNING | `AttemptLease` expiry, not redelivered/retried | COMPLETED(RESPONDER_LOST) |
| RUNNING | `AttemptTimeout`/`Progress` expiry with retry (`Next::StopAndRetryAt`) | BACKOFF (current_attempt = n+1; attempt n stopping, non-current) |
| RUNNING | `AttemptTimeout`/`Progress` expiry without retry, `cancel`, `CallDeadline`, collect satisfied (branch) | RUNNING (stopping, pending outcome) |
| RUNNING (pending outcome) | last live attempt ends, current or not (winning result / cancel ack / failure / lease expiry / `StopGrace`) | COMPLETED (§11.10 step 5) |
| BACKOFF | `RetryDue` → `dispatch` (or no usable group → §13.3) | QUEUED / BACKOFF / COMPLETED |
| ADMITTED/WAITING/QUEUED/BACKOFF, no live stopping attempt | `cancel` / `CallDeadline` | COMPLETED(CANCELLED / DEADLINE_EXCEEDED); queued invocations deleted |
| QUEUED/BACKOFF with a live (older) stopping attempt | `cancel` / `CallDeadline` | RUNNING (pending outcome); queued invocations deleted |
| broadcast call | collect decided or call deadline | `decided_outcome` set (finished for callers); COMPLETED when all branches terminal |

Table-wide rule: every "→ COMPLETED" above (other than a winning `OK`/non-retryable declared `APP_ERROR`) means "→ COMPLETED, **or RUNNING with that outcome as pending outcome if another attempt of the call/branch is still live** (§11.10 step 4a)". Any actual transition to COMPLETED deletes queued invocations, expiry entries, group in-flight members and quota slots of the call/branch.

### E.2 Dedup record

`(none) → IN_FLIGHT` on admit (no time expiry, §14.4); `IN_FLIGHT → COMPLETED` on cacheable final outcome; `IN_FLIGHT → (none)` on releasing outcome, or treated as absent when its call record is missing; `COMPLETED → (none)` at `expires_at` (lazy + sweep).

### E.3 Registration

`(none) → LIVE` on register; `LIVE → LIVE` on renew; `LIVE → (none)` on deregister or lease expiry (lazy + sweep); `LIVE → LIVE(rebound)` on resume.

### E.4 Stream channel

`OPEN → HALF_CLOSED(dir)` on `END` marker; `→ CLOSED` at call terminal; items trimmed as read; deleted at terminal + 1 min.

---

## Appendix F — Backend conformance test catalogue

Each item is a test (or group) in `ostrel-backend::conformance`. All run with an injected/controllable clock unless stated.

**Meta & contracts**: F1 `now` monotonic non-decreasing; F2 `put_revision` first write; F3 identical content → `Unchanged`; F4 stale `expect_seq` → `SeqMismatch`; F5 `contracts(since)` returns only newer; F6 delete contract; F7 revisions history order; F8 concurrent pushes: exactly one wins per seq.

**Nodes & membership**: F9 node heartbeat/expiry/`NodeLease` claim; F10 register idempotent by reg_id; F11 re-bind on resume updates node/session; F12 renew extends lease; F13 expired registration absent from `members` without sweep; F14 deregister; F15 `MembershipChanged` published; F16 advertised credits reflected.

**Admission**: F17 new call admitted, deadline entry created; F18 rate quota exact under 50 parallel admits; F19 concurrency quota slots released on terminal; F20 concurrency slot of a missing/terminal call is pruned (at the limit, and by the sweeper) — never released early by time; F21 throttled admit leaves no call/dedup record; F22 dedup new/attach/conflict/cached/not-cached; F23 dedup attach consumes rate but not concurrency; F24 expired dedup record treated absent.

**Dispatch & claim**: F25 dispatch QUEUED + `Enqueued` notification; F26 claim respects `max`; F27 claim fairness across ops; F28 `group_max_in_flight` enforced across parallel claimers; F29 `avoid_session` skip then allow after 1 s; F30 unassigned queue claimable by any group; F31 queue expiry → `Queue` claimable; F32 two claimers never get the same invocation; F33 claim creates lease/timeout/progress expiry entries.

**Completion & resolution**: F34 first-wins; F35 late completion of older attempt wins if first; F36 `AlreadyCompleted` for losers; F37 `RetryAt` → BACKOFF + `RetryDue`; F38 `Redeliver` → QUEUED same group attempt+1; F39 final completion releases quotas, ginflight, expiry entries, updates dedup per §14.6 (each outcome); F40 stale resolve → `Stale`; F41 broadcast collect ALL/FIRST_OK/QUORUM incl. early exit and cancel flags; F42 cached result size limit.

**Progress & cancel**: F43 progress renews lease and re-homes node; F44 progress on an ended attempt (result accepted, superseded by a winner, lease expired, call terminal) → GONE; F45 cancel unclaimed → CANCELLED executed NO, queue entry removed; F46 cancel running → flag + `CancelAttempt` to attempt node; F47 cancel terminal no-op; F48 cancel by key respects scope; F49 deadline on running keeps dedup IN_FLIGHT until stop; late OK cached.

**Streams**: F50 append contiguous seq; F51 duplicate append idempotent; F52 seq conflict; F53 credits enforced (items & bytes); F54 grant monotonic; F55 read from seq and trimming; F56 END marker; F57 idle expiry entry refreshed on append; F58 append to terminal call → Closed.

**Expiry & sweep**: F59 `claim_expired` visibility timeout (claim, no ack, reappears after claim_ttl); F60 parallel reapers never both transition; F61 `ack_expired`; F62 sweep each kind removes only expired; F63 lazy expiry for every record type without sweep.

**Notifications**: F64 every documented event published; F65 system converges with notifications disabled (polling-only end-to-end scenario).

**Faults**: F66 backend unavailable for N ops then recovers (idempotent methods retried safely); F67 node dies between claim and Invocation send → lease expiry path; F68 duplicate method invocations (network retry) produce no double effects.

**Crypto & audit**: F69 `put_dek` idempotent, `dek` retrieval, expiry; F70 audit append/list/retention.

**Added after review**: F71 group in-flight set returns to 0 after: retry, redelivery, attempt timeout, progress timeout, superseded attempt, every broadcast branch end, stop completion; F72 `admit` replay by call_id returns the same admission; F73 `Dispatch` watchdog dispatches an ADMITTED call whose node died; F74 `CallDeadline` on ADMITTED; F75 queued invocations deleted when a call/branch becomes terminal (collect satisfied with queued branches; late win while redelivery queued); F76 claim drops stale invocations (non-current attempt, terminal or cancelled call); F77 non-current attempt `Cancelled`/`Failed`/retryable error does not end the call; F78 stopping attempt finalized by result / cancel ack / lease expiry / `StopGrace`; F79 AMO attempt timeout keeps dedup IN_FLIGHT until stop completes; F80 `claim_invocations` replay by claim_id; F81 `complete` exact replay returns `Accepted`; F82 `grant` publishes and `stream_state` reflects grants; END marker needs no credit; F83 ALO broadcast waits backend-driven and is dispatched by a reaper when members appear; F84 pre-claim NO_RESPONDERS/OVERLOADED with retry_on → BACKOFF; F85 RetryDue with no usable group; F86 dedup IN_FLIGHT record treated absent when its call record is missing; F87 non-current stopping attempt: `progress` returns `CANCEL_REQUESTED`, it can still win, its lease/StopGrace expiry ends only itself (replaces the "GONE for non-current" expectation in F44, which now applies only to ended attempts); F88 cancel/deadline while attempt n+1 is queued and attempt n is stopping → call stays RUNNING with pending outcome until n ends, **then completes** with the pending outcome; F89 cancel marks running attempts stopping; cancel ack → `CANCELLED`; ignored cancel → final at `StopGrace` when configured, never otherwise; F90 redelivered invocation stays claimable until the deadline; F91 two ops in one registration with different `group_max_in_flight` limits; F92 ALO broadcast wait re-schedule (WAITING → WAITING); F93 concurrency check skipped for dedup attach; slots of missing/terminal calls pruned; F94 `calls:node` set add/remove; F95 broadcast deadline yields `INCOMPLETE` with branches, never bare `DEADLINE_EXCEEDED`; decided broadcast treated as finished by cancel/attach; F96 two stopping attempts at the deadline where the non-current one ends last → call completes; F97 `StopAndRetryAt`: attempt n stays live and non-current, cancel-ack or lease expiry of n during the backoff does not finalize or redeliver, attempt n+1 dispatched at `retry_at`; F98 `admit` replay of `Admitted`/`Attached`/`Conflict` results consumes no extra rate; a `Throttled` admit is not cached: throttled → quota frees → retry with the same call_id → `Admitted`; F99 `Queue` expiry at/after the deadline defers to deadline handling; F100 node-driven AMO wait lease: waiting node dies → reaper dispatches within 2 × `wait_recheck_interval` once members exist; F101 after `StopAndRetryAt`, attempt n+1 ends with a non-winning final outcome while attempt n is live → pending outcome; dedup, group and quota slots held until n ends; n can still win; F102 first pending outcome wins (deadline then cancel, cancel then deadline); cancel of a BACKOFF branch with a live stopping attempt removes `RetryDue`; F103 `Wait`/`Queue` expiry at or after the deadline defers to deadline handling; F104 redeliveries do not consume `max_attempts`; F105 automatic heartbeats do not re-arm `Progress`; only `ctx.progress` reports do.

