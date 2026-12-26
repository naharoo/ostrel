# Architecture

How the Ostrel codebase is organised and which way dependencies may point. The runtime architecture (nodes, Backend, request flow) is in [spec §3](spec/03-architecture.md); the decisions behind this document are [ADR 0023](adr/0023-clean-architecture-crate-dependency-rule.md) and [ADR 0024](adr/0024-solid-and-dry.md).

## The dependency rule

Ostrel follows Clean Architecture: source dependencies point inward, from mechanisms (transports, storage, frameworks) towards policy (call semantics). Inner layers know nothing about outer ones.

```
 driving adapters          domain / use cases            ports            driven adapters
 (edge-grpc, edge-http, ─▶ (core, registry, auth, ─▶ (Backend, Clock, ◀─ (backend-memory,
  control)                  crypto)                   KeyProvider)         backend-redis,
                                                                           backend-postgres)
                                      │
                                      ▼
                         foundation (proto, config)

 composition root: the `ostrel` binary — the only crate that names concrete adapters and wires them together
```

The allowed crate-to-crate edges and the frameworks each layer may not use are defined **only** in [`architecture/dependency-rules.toml`](architecture/dependency-rules.toml) and checked by `just arch` (part of `just ready` and CI). Read that file for the exact matrix; do not restate it elsewhere. Changing it is an architecture decision: write an ADR.

## Layers and crates

| Layer | Crates | Role |
|---|---|---|
| Foundation | `ostrel-gateway-proto`, `ostrel-proto`, `ostrel-values`, `ostrel-config` | The gateway and options protobuf types, the identifier newtypes of calls, registrations and ops, descriptor canonicalisation and content hash (one implementation for registry and codegen), and the reading of the `(ostrel.op)` options, all in `ostrel-gateway-proto`, which is published and depends on no Ostrel crate; the internal records the Backend stores (`ostrel.internal.v1`), in `ostrel-proto`, which is never published and builds on the gateway crate, so that the crates which touch the records are the ones that name it; the values only the server crates share (Backend time `Ts`, the node and DEK identifiers, the bounds of a call's frame fields), in `ostrel-values`, which is never published, so that none of them becomes part of a published API; cluster config schema, loading and structural validation. `ostrel-config` builds on `ostrel-gateway-proto` and reads config values straight into its identifier newtypes and Op Policy enums. No I/O frameworks. |
| Ports | `ostrel-backend` | The `Backend` trait and its types, `Capabilities`, the `Clock` port, and the conformance suite that defines what a correct Backend is, with its fixture and fault injection (cargo feature `conformance`, for tests only). |
| Domain / use cases | `ostrel-core`, `ostrel-registry`, `ostrel-auth`, `ostrel-crypto` | All of Ostrel's rules: call lifecycle, outcomes, retries, dedup, broadcast, streams, cancellation (core); contracts, options, Op Policy layer merge and caps, semantic and breaking-change rules, the push pipeline, the node's latest revisions and payload schema validation (registry); CEL, tokens, attributes, authorization (auth); payload envelope and the `KeyProvider` port (crypto). |
| Driven adapters | `ostrel-backend-memory`, `ostrel-backend-redis`, `ostrel-backend-postgres` | Implement the `Backend` port. Never imported by domain crates. |
| Driving adapters | `ostrel-edge-grpc`, `ostrel-edge-http`, `ostrel-control` | Translate a transport (gRPC frames, HTTP/SSE, Admin API/UI/MCP) into core use cases and back; `ostrel-control` also spawns the tasks of its writes, so that a write and its audit record outlive the request, and the node's drain waits for them. They hold no business rules and do not see the Backend: core exposes the use cases and re-exports the types they need. What both data listeners share lives in `ostrel-core`, because a driving adapter may not depend on another: the call use cases (`call_use_cases`), the drain (`drain`), the waits (`waits`), the node's wall clock for a token (`wall_clock`), the wire form of an instant (`wire_time`), where a call stands (`call_status`), the stream of a caller (`caller_stream`), the types of an audit listing (`audit`) and of a calls listing (`call_listing`), which the Admin API's reads exchange through closures the node binds, and the conversation of the party of an accepted call (`call_conversation`), which each listener frames for itself through the `PartyLink` trait. Three more modules sit in the core because the admission or the conversation needs them, and one edge names each: `json_transcoding` (JSON to protobuf and back, run inside the admission so that both edges hash one request alike; the HTTP edge only names its error), `call_revision` (the revision a call ran under, in which the HTTP edge tells a result) and `stream_forward` (what a conversation forwards of a stream's channels to its client, which the gRPC `Invoke` and the gRPC Session both drive). |
| Composition root | `ostrel` | CLI subcommands, startup and shutdown, choosing and constructing adapters from config. |
| Clients | `ostrel-sdk`, `ostrel-codegen` | The Rust SDK runtime and the stub generator. They depend only on `ostrel-gateway-proto`, never on server crates; both are published, and the gateway crate with them. |
| Test support | `ostrel-contract-fixtures`, `ostrel-testkit`, `ostrel-e2e` | The example contracts with their generated stubs; an in-process node and the other shared test doubles; end-to-end and acceptance tests. |
| Tooling | `xtask` | Repository automation (`cargo xtask arch`, `cargo xtask links`, `cargo xtask account-guard`). |

## What lives outside the crates

| Where | What |
|---|---|
| `Dockerfile`, `.dockerignore`, `scripts/` | The release image (distroless static, user 65532) built from the two static musl binaries of `just dist`, the checks on it (`image-test.sh`, `assert-allocator.sh`, `require-free-image-tag.sh`) and the script of `just kind-acceptance`. |
| `.github/workflows/release.yml` | Publishes the image and the binaries when the maintainer pushes a tag `v<version>`; a pull request runs the same up to publishing, with the image of each architecture started (the other one under emulation); `ci.yml` runs the examples on `kind` (`kind-acceptance`) on a node image below Kubernetes 1.30 and on the current one. |
| `deploy/examples/` | One manifest file for each kind of Kubernetes object a cluster of nodes needs, run by `kind-acceptance` and checked by the `ostrel` crate's `deploy_examples_test`. |
| `examples/` | One demo for each milestone, run by `just demo`. |

The sampler lease is the one cluster-wide singleton a node takes: the `Backend` grants it to one node at a time (`acquire_sampler`, `release_sampler`), and the holder alone reads `cluster_counts` and exposes the four sampled gauges.

## Ports: the only abstraction seams

| Port | Defined in | Implementations |
|---|---|---|
| `Backend` | `ostrel-backend` | `ostrel-backend-memory`, `ostrel-backend-redis`, `ostrel-backend-postgres` |
| `Clock` | `ostrel-backend` | `SystemClock`; `ManualClock`, compiled into every build and constructed only by tests and the conformance suite |
| `KeyProvider` | `ostrel-crypto` | `static`, `aws-kms` (cargo feature) |

These three ports are the only abstraction seams. `DekStore` in `ostrel-crypto` is not a fourth: it is the `Backend` narrowed to the two methods the DEK lifecycle uses (`put_dek` and `dek`), so that the lifecycle is tested against a map, and the node fills it from the `Backend` it opened (`BackendDeks`), the only implementation outside tests. A crate the dependency rules keep from `ostrel-backend`, where `Clock` is defined, takes time as a narrow injected seam that the composition root fills from the `Clock` port: `WarmupClock` in `ostrel-auth` and `Wait`/`Waits` and `WallClock` in `ostrel-core`, which both listeners take. Such a seam carries only the readings and waits its crate needs and is never a second source of time. A test that must replace I/O passes plain functions or values instead of a new trait. One-implementation interfaces, "manager" layers and pass-through wrappers are not added.

## Where each part of the spec lives

| Spec | Crate(s) |
|---|---|
| [§5](spec/05-binary-subcommands.md) Binary & subcommands, [§6](spec/06-deployment-runtime.md) Deployment & runtime | `ostrel` (startup, drain, probes, `migrate`, `config check`, `ctl` (the Admin API's client with its credentials cache, `ctl/`), `contract`, `keygen`, `secret hash`, busybox codegen entry) |
| [§7](spec/07-configuration.md) Configuration | `ostrel-config` (schema, loading, secrets references, structural checks); `ostrel-registry` ([§7.2](spec/07-configuration.md) layer merge, [§7.3](spec/07-configuration.md) caps); `ostrel` (`config check` orchestration incl. CEL compilation via `ostrel-auth`) |
| [§8](spec/08-contracts-idl.md) Contracts & IDL | `ostrel-gateway-proto` (`options.proto`, option parsing); `ostrel-registry` (the options' use in the registry) |
| [§9](spec/09-registry.md) Registry | `ostrel-registry`; [§9.2](spec/09-registry.md) canonical form and content hash in `ostrel-gateway-proto` |
| [§10](spec/10-op-policy.md) Op Policy | `ostrel-registry` (defaults, resolution, source layers); `ostrel-core` ([§10.2](spec/10-op-policy.md) snapshot, [§10.3](spec/10-op-policy.md) caller tightening) |
| [§11](spec/11-call-lifecycle.md)–[§17](spec/17-cancellation-detach-attach.md) Calls, outcomes, retries, dedup, broadcast, streams, cancellation | `ostrel-core` |
| [§18](spec/18-responders.md) Responders | `ostrel-core` (session use cases); `ostrel-edge-grpc` (Session frames); `ostrel-sdk` (client side) |
| [§19](spec/19-backend-abstraction.md) Backend abstraction | `ostrel-backend` (trait, types, conformance suite) |
| [§20](spec/20-backend-memory.md) In-memory backend | `ostrel-backend-memory` |
| [§21](spec/21-backend-redis.md) Redis backend, [Appendix D](spec/d-redis-key-schema.md) | `ostrel-backend-redis` |
| [§21a](spec/21a-backend-postgres.md) Postgres backend, [Appendix G](spec/g-postgres-schema.md) | `ostrel-backend-postgres` |
| [§22](spec/22-clustering-reapers.md) Clustering, reapers, notifications | `ostrel-core` (reapers, sweepers, polling), each reaper kind and sweeper family run by the `ostrel` binary on a task of its own that it restarts if it panics; backends (expiry index, notifications) |
| [§23](spec/23-edge-grpc.md) gRPC edge, [Appendix A.2](spec/a-protobuf-files.md) | `ostrel-edge-grpc`; protos in `ostrel-gateway-proto` |
| [§24](spec/24-edge-http.md) HTTP + SSE edge | `ostrel-edge-http` (routes, content negotiation, the status table and problem documents, call resources, SSE, CORS); JSON transcoding in `ostrel-core`; the `http` listener served through `ostrel`'s `serving()`, with its TLS reloaded on the node's clock |
| [§25](spec/25-auth.md) Authentication & authorization | `ostrel-auth`; the [§25.2.1](spec/25-auth.md) OAuth routes of data listeners in `ostrel-edge-http` (`oauth`); UI/CLI login flows of [§25.4](spec/25-auth.md) in `ostrel-control` and `ostrel` |
| [§26](spec/26-quotas-capacity.md) Quotas & capacity | `ostrel-core` (local mode, decisions); backends (exact mode, inside `admit` and `claim_invocations`) |
| [§27](spec/27-payload-encryption.md) Payload encryption | `ostrel-crypto`; applied by `ostrel-core` before data reaches the Backend |
| [§28](spec/28-observability.md) Observability | `ostrel` (the JSON logger, the Metered Backend that measures every Backend call and the end of every attempt and call, the `/metrics` route); `ostrel-core` (the metrics and their one spelling, `measure_end`, the call context of a log line); the edge and the reapers log inside the call's span; OpenTelemetry lives in `ostrel` alone (the span exporter, its queue and the OTLP transports), which fills the span sink of `ostrel-core`, where a span is plain data with no telemetry dependency; `ostrel-sdk` takes the OpenTelemetry API crate only, to read the current context and start `ostrel.call` and `ostrel.handle` under the application's tracer provider |
| [§29](spec/29-control-plane.md) Control plane | `ostrel-control`; `ostrel ctl` CLI in `ostrel` |
| [§30](spec/30-sdks-codegen.md) SDKs & codegen | `ostrel-sdk`, `ostrel-codegen`, `sdks/*` (from M9) |
| [Appendix E](spec/e-state-machines.md) state machines | `ostrel-core` (decisions); backends (atomic transitions) |
| [Appendix F](spec/f-conformance-catalogue.md) conformance catalogue | `ostrel-backend` (`conformance` module) |

## Invariants every change must keep

These architectural rules of [spec §3.4](spec/03-architecture.md) and [§19.1](spec/19-backend-abstraction.md) are the ones most easily broken by accident:

- Calls are addressed by `call_id`, never by connection; nodes never talk to each other directly.
- Notifications are hints: every waiting component also polls and converges without them.
- Expiry and deadline comparisons happen inside the Backend with the Backend's clock.
- The core owns policy, the Backend owns state: an adapter never evaluates CEL, decides retries or computes timeouts. Each Backend method is one atomic, idempotent-where-retried state transition.
- Every request is authenticated, authorised and validated before any Backend write except rate-limit accounting.
