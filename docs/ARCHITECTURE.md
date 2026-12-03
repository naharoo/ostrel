# Architecture

How the Ostrel codebase is organised and which way dependencies may point. The runtime architecture (nodes, Backend, request flow) is in [spec §3](spec/03-architecture.md); the decisions behind this document are [ADR 0023](adr/0023-clean-architecture-crate-dependency-rule.md) and [ADR 0024](adr/0024-solid-and-dry.md).

## The dependency rule

Ostrel follows Clean Architecture: source dependencies point inward, from mechanisms (transports, storage, frameworks) towards policy (call semantics). Inner layers know nothing about outer ones.

```
 driving adapters          domain / use cases            ports            driven adapters
 (edge-grpc, edge-http, ─▶ (core, registry, auth, ─▶ (Backend, Clock, ◀─ (backend-memory,
  control)                  crypto)                   KeyProvider)         backend-redis)
                                      │
                                      ▼
                         foundation (proto, config)

 composition root: the `ostrel` binary — the only crate that names concrete adapters and wires them together
```

The allowed crate-to-crate edges and the frameworks each layer may not use are defined **only** in [`architecture/dependency-rules.toml`](architecture/dependency-rules.toml) and checked by `just arch` (part of `just ready` and CI). Read that file for the exact matrix; do not restate it elsewhere. Changing it is an architecture decision: write an ADR.

## Layers and crates

| Layer | Crates | Role |
|---|---|---|
| Foundation | `ostrel-proto`, `ostrel-config` | Wire and internal protobuf types, shared identifier newtypes, descriptor canonicalisation and content hash (one implementation for registry and codegen); cluster config schema, loading and structural validation. `ostrel-config` builds on `ostrel-proto` and reads config values straight into its identifier newtypes and Op Policy enums; `ostrel-proto` depends on no Ostrel crate. No I/O frameworks. |
| Ports | `ostrel-backend` | The `Backend` trait and its types, `Capabilities`, the `Clock` port, and the conformance suite that defines what a correct Backend is, with its fixture and fault injection (cargo feature `conformance`, for tests only). |
| Domain / use cases | `ostrel-core`, `ostrel-registry`, `ostrel-auth`, `ostrel-crypto` | All of Ostrel's rules: call lifecycle, outcomes, retries, dedup, broadcast, streams, cancellation (core); contracts, options, Op Policy layer merge and caps, semantic and breaking-change rules, the push pipeline, the node's latest revisions and payload schema validation (registry); CEL, tokens, attributes, authorization (auth); payload envelope and the `KeyProvider` port (crypto). |
| Driven adapters | `ostrel-backend-memory`, `ostrel-backend-redis` | Implement the `Backend` port. Never imported by domain crates. |
| Driving adapters | `ostrel-edge-grpc`, `ostrel-edge-http`, `ostrel-control` | Translate a transport (gRPC frames, HTTP/SSE, Admin API/UI/MCP) into core use cases and back. They hold no business rules and do not see the Backend: core exposes the use cases and re-exports the types they need. |
| Composition root | `ostrel` | CLI subcommands, startup and shutdown, choosing and constructing adapters from config. |
| Clients | `ostrel-sdk`, `ostrel-codegen` | The Rust SDK runtime and the stub generator. They depend only on `ostrel-proto`, never on server crates. |
| Test support | `ostrel-testkit`, `ostrel-e2e` | Shared fixtures and an in-process node; end-to-end and acceptance tests. |
| Tooling | `xtask` | Repository automation (`cargo xtask arch`). |

## Ports: the only abstraction seams

| Port | Defined in | Implementations |
|---|---|---|
| `Backend` | `ostrel-backend` | `ostrel-backend-memory`, `ostrel-backend-redis` |
| `Clock` | `ostrel-backend` | `SystemClock`; `ManualClock`, compiled into every build and constructed only by tests and the conformance suite |
| `KeyProvider` | `ostrel-crypto` | `static`, `aws-kms` (cargo feature) |

These three ports are the only abstraction seams. A test that must replace I/O passes plain functions or values instead of a new trait. One-implementation interfaces, "manager" layers and pass-through wrappers are not added.

## Where each part of the spec lives

| Spec | Crate(s) |
|---|---|
| §5 Binary & subcommands, §6 Deployment & runtime | `ostrel` (startup, drain, probes, `migrate`, `config check`, `ctl`, `contract`, `keygen`, `secret hash`, busybox codegen entry) |
| §7 Configuration | `ostrel-config` (schema, loading, secrets references, structural checks); `ostrel-registry` (§7.2 layer merge, §7.3 caps); `ostrel` (`config check` orchestration incl. CEL compilation via `ostrel-auth`) |
| §8 Contracts & IDL | `ostrel-proto` (`options.proto`); `ostrel-registry` (option parsing) |
| §9 Registry | `ostrel-registry`; §9.2 canonical form and content hash in `ostrel-proto` |
| §10 Op Policy | `ostrel-registry` (defaults, resolution, source layers); `ostrel-core` (§10.2 snapshot, §10.3 caller tightening) |
| §11–§17 Calls, outcomes, retries, dedup, broadcast, streams, cancellation | `ostrel-core` |
| §18 Responders | `ostrel-core` (session use cases); `ostrel-edge-grpc` (Session frames); `ostrel-sdk` (client side) |
| §19 Backend abstraction | `ostrel-backend` (trait, types, conformance suite) |
| §20 In-memory backend | `ostrel-backend-memory` |
| §21 Redis backend, Appendix D | `ostrel-backend-redis` |
| §22 Clustering, reapers, notifications | `ostrel-core` (reapers, sweepers, polling); backends (expiry index, notifications) |
| §23 gRPC edge, Appendix A.2 | `ostrel-edge-grpc`; protos in `ostrel-proto` |
| §24 HTTP + SSE edge | `ostrel-edge-http` |
| §25 Authentication & authorization | `ostrel-auth`; the §25.2.1 OAuth routes of data listeners in `ostrel-edge-grpc` (`oauth`); UI/CLI login flows of §25.4 in `ostrel-control` and `ostrel` |
| §26 Quotas & capacity | `ostrel-core` (local mode, decisions); backends (exact mode, inside `admit` and `claim_invocations`) |
| §27 Payload encryption | `ostrel-crypto`; applied by `ostrel-core` before data reaches the Backend |
| §28 Observability | `ostrel` (telemetry setup); spans, logs and metrics emitted where the work happens |
| §29 Control plane | `ostrel-control`; `ostrel ctl` CLI in `ostrel` |
| §30 SDKs & codegen | `ostrel-sdk`, `ostrel-codegen`, `sdks/*` (from M3) |
| Appendix E state machines | `ostrel-core` (decisions); backends (atomic transitions) |
| Appendix F conformance catalogue | `ostrel-backend` (`conformance` module) |

## Invariants every change must keep

These architectural rules of [spec §3.4](spec/03-architecture.md) and [§19.1](spec/19-backend-abstraction.md) are the ones most easily broken by accident:

- Calls are addressed by `call_id`, never by connection; nodes never talk to each other directly.
- Notifications are hints: every waiting component also polls and converges without them.
- Expiry and deadline comparisons happen inside the Backend with the Backend's clock.
- The core owns policy, the Backend owns state: an adapter never evaluates CEL, decides retries or computes timeouts. Each Backend method is one atomic, idempotent-where-retried state transition.
- Every request is authenticated, authorised and validated before any Backend write except rate-limit accounting.
