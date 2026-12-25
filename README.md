<div align="center">

<img src="docs/assets/logo.svg" width="300" alt="Ostrel">

<b>Reliable RPC between your services, declared in the contract.</b>

<p>The missing middle between a service mesh and a workflow engine.</p>

<p>
<a href="https://github.com/naharoo/ostrel/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/naharoo/ostrel/ci.yml?branch=master&style=flat-square&label=ci" alt="ci"></a>
<a href="https://github.com/naharoo/ostrel/releases"><img src="https://img.shields.io/github/v/release/naharoo/ostrel?style=flat-square" alt="release"></a>
<a href="https://crates.io/crates/ostrel-sdk"><img src="https://img.shields.io/crates/v/ostrel-sdk?style=flat-square&label=crates.io" alt="crates.io"></a>
<a href="https://github.com/naharoo/ostrel/pkgs/container/ostrel"><img src="https://img.shields.io/badge/ghcr.io-ostrel-1f6feb?style=flat-square" alt="container"></a>
<a href="LICENSE"><img src="https://img.shields.io/github/license/naharoo/ostrel?style=flat-square" alt="license"></a>
</p>

<p>
<a href="#-quick-start"><b>Quick start</b></a> •
<a href="#-features"><b>Features</b></a> •
<a href="#-how-ostrel-compares"><b>Comparison</b></a> •
<a href="#-benchmarks"><b>Benchmarks</b></a> •
<a href="#-sdks"><b>SDKs</b></a> •
<a href="#-use-ostrel-with-your-coding-agent"><b>Agents</b></a> •
<a href="docs/guide/README.md"><b>Docs</b></a>
</p>

</div>

---

> **Status: pre-1.0.** Ostrel is under active development. It follows [SemVer](https://semver.org): while the version is below 1.0.0, minor releases (0.x → 0.y) may contain breaking changes to the RPC API, contract options, configuration keys, the CLI, SDK APIs and the Backend's stored state. Breaking changes are called out in the [release notes](https://github.com/naharoo/ostrel/releases).

**Ostrel sits between your services.** Clients hold durable connections to it: **Callers** invoke operations by name (`acme.orders.v1.Orders/Create`) and never learn which process answers; **Responders** register to serve operations in named groups, and Ostrel load-balances, retries, redelivers and broadcasts among them. Everything a call needs — timeouts from seconds to *hours*, delivery guarantees, deduplication, quotas, authentication, authorization, flow control — is declared once, in the protobuf contract, and enforced centrally: never re-implemented per client library, per team, per language.

![Callers invoke operations by name; stateless Ostrel nodes enforce the contract's policy and deliver to Responder groups; all shared state lives in the pluggable Backend.](docs/assets/architecture.svg)

<p align="center"><sub>Nodes are stateless; a call's state lives in the Backend. That one decision is why a call survives node deaths, redeploys and broken connections.</sub></p>

## 🚀 Quick start

### 1. Run a dev node

```sh
cargo install ostrel   # or a prebuilt binary from the releases page

# in-memory Backend, permissive auth, web UI at http://localhost:7790/ui/ —
# dev mode is a subcommand, never a config: production cannot become this by accident
ostrel dev
```

### 2. Push a contract

```sh
ostrel contract push --package acme.orders.v1 orders.proto
```

### 3. Call an operation — plain HTTP, no SDK needed

```sh
curl -X POST http://localhost:7710/v1/ops/acme.orders.v1.Orders/Create \
  -H 'Content-Type: application/json' \
  -d '{"orderId": "o-1", "tenantId": "t-1"}'
```

JSON is transcoded to protobuf and validated against the contract's revision; the same call works in binary protobuf, asynchronously (`Prefer: respond-async` → `202` and a call resource you can poll, long-poll or follow over SSE), or from any SDK. With no Responder registered the call waits (up to the op's `wait_for_responder`) and ends `NO_RESPONDERS`; start one with the [Rust responder example](docs/guide/contracts.md#serving-operations-rust) and the same call completes — retried, deduplicated and authorized exactly as the contract says. Writing tests? `ostrel-testkit` runs this whole node *in-process* with a manual clock: real handlers, real calls, no Docker, no sleeps. From here: [contracts, calling and serving](docs/guide/contracts.md), then [deployment](docs/guide/deployment.md) when it leaves the laptop.

## ✨ Features

### 📜 The contract is the whole policy

- **Plain protobuf, declarative everything** — operations are ordinary `rpc` declarations; timeouts, delivery, retries, idempotency, authorization, quotas, stream windows, payload limits and visibility are `ostrel.op` options on them. One reviewed file is the whole behaviour.
- **A Registry that refuses breaking changes** — pushes become immutable, numbered revisions after a full pipeline (naming, semantics, CEL compilation and type-checking, servability); breaking changes within a major version are refused with stable rule codes and element paths. Structural diffs between any two revisions, with a breaking-change report, from the API, the UI or `ostrel ctl`.
- **Every payload validated on every call** — against the call's pinned revision, including the enforced subset of protovalidate rules; unknown JSON fields rejected by default.
- **Typed errors end to end** — declared application errors are message types in the contract and arrive typed at the Caller as a generated error union; anything undeclared ends the attempt sanitized and never leaks internals.
- **Layered policy with hard caps** — built-in defaults ← cluster defaults ← service defaults ← the op ← group overrides ← caller tightening. A Caller can only tighten, never loosen, and cluster `caps` bound everything.
- **Push from CI, safely** — `registry.ownership` rules let a GitHub Actions OIDC identity push exactly its own packages, and nothing else.

### 🔁 Resilient by default

- **Durable calls** — call state lives in the Backend, not on a node: a 45-minute call survives node restarts, redeploys and broken connections. Rolling restarts lose no in-flight unary call.
- **Retries where they belong** — declared in the contract, executed inside Ostrel with exponential backoff, full jitter, retryable-outcome selection, a preference for a different Responder, and retry headroom before the deadline. Three retries across two Responders is still one `.await` in caller code.
- **At-least-once with lease redelivery** — if a Responder dies mid-attempt, its lease expires and the call is redelivered to another instance; every node runs reapers that recover work from a dead peer.
- **Idempotency and deduplication** — a key from a request field or header, a dedup window, a CEL-computed scope (per tenant, per client, …); a duplicate *joins the original call* and gets its stored result — the Handler does not run twice.
- **Detach, re-attach, progress, cancel** — `start()` a call and detach; attach again later from another process, through any broken connection, or by idempotency key; receive live progress reports; cancellation propagates to the running Handler with acknowledged-stop semantics.
- **An honest answer to "did it run?"** — every failure carries `executed: YES / NO / UNKNOWN`, the one bit that decides whether repeating a call is safe.
- **Backpressure everywhere** — Responders advertise capacity as credits and are never pushed more; streams are credit-flow-controlled in both directions; per-group in-flight bounds and GCRA rate + concurrency quotas keyed by CEL expressions.

### 🔐 Security that is in the gateway, not in your code

- **A real OAuth 2.0 authorization server for your workloads** — RFC 6749/8414/9068: token endpoint, discovery metadata, JWKS, short-lived `at+jwt` tokens, key rotation. SDKs refresh tokens automatically.
- **Zero-secret service identity** — with federation, a Kubernetes pod authenticates with its projected ServiceAccount token and a CI job with its OIDC token: no secret issued, stored or rotated. `private_key_jwt` and argon2id-hashed client secrets also supported.
- **End users, on whose behalf** — Ostrel is a resource server for your external OIDC issuers; calls carry a user, with identity attributes extracted by CEL mappings and forwarded to Handlers.
- **Per-operation CEL authorization, deny by default** — `call`, `serve` and `cancel` rules over client labels, user claims, tenant and even decoded request fields, compiled and type-checked at contract push, not at runtime.
- **Payloads encrypted at rest** — optional envelope encryption per op (AWS KMS or a static key), covering stored requests, results and user attributes; retention is minimized by design, and tokens are never logged.

### 🧬 Typesafe SDKs, generated from your contract

- **Four first-class SDKs** — Rust, Java, TypeScript and Python, one version line with the binary. All reconnect, resume sessions and re-attach to running calls transparently; capability negotiation keeps older SDKs working.
- **Generated, typed, checked** — `protoc-gen-ostrel` (also a buf plugin; in Rust, a `build.rs` hook) generates a typed client per service, a Handler trait or interface per service, declared-error unions and op constants over each language's standard protobuf types. Generated code embeds the contract hash and its required runtime range — a mismatch fails at *build* time.
- **Test kits in every language** — an in-process node with a manual clock for Rust; Testcontainers kits for Java and Python; a docker-driven kit for TypeScript. Real nodes in tests, no mocks of the gateway.
- **Four exchange patterns** — request-response, server-stream, client-stream and bidirectional channel, derived from the protobuf `stream` keywords; plus **Broadcast**: one call delivered to one Responder in every group, decided by `ALL`, `FIRST_OK` or `QUORUM(n)`.

### 🔭 Observability that fits your existing stack

- **One trace, end to end** — W3C Trace Context in, OTLP out: the caller SDK's span, the node's admission, every attempt, and the Responder's handler span land in *one trace* in whatever you already run — Jaeger, Tempo, Datadog, Honeycomb. Retries are sibling attempt spans; a deduplicated duplicate links to the original call; a call that lived for hours across three nodes is still one trace.

![One OpenTelemetry trace: the caller SDK's span, the node's admission, two attempts across two Responders after a retry, and both handler spans.](docs/assets/trace.svg)

- **Correlated structured logs** — JSON lines carrying `trace_id`, `span_id`, `call_id`, op, attempt and outcome; payloads and tokens never logged (payloads only per-op opt-in, at DEBUG, truncated).
- **Prometheus / OpenMetrics with exemplars** — call rates by outcome, latency, queue depth, free credits, registrations, auth failures, Backend health; a latency sample carries the trace id of the call behind it, so a dashboard click lands in the trace.
- **An audit log** — every control-plane write, allowed or refused, with actor, surface, target and outcome; queryable, retained, never edited.

### 🧰 Operations included

- **One stateless binary, Kubernetes-native** — Deployment + HPA, a migrate Job, probes, TLS certificates hot-reloaded from disk, and graceful drain that moves clients elsewhere without failing in-flight unary calls.
- **A pluggable Backend, by design** — all shared state sits behind one abstraction with a conformance suite every adapter must pass, so semantics never differ between Backends. Today: in-memory (single node), Redis (standalone or Sentinel) and **PostgreSQL** (15 or later, behind a transaction pooler if you run one). On the roadmap: a **replicated in-memory Backend** where Ostrel nodes form a quorum among themselves — HA with no external store at all.
- **A built-in web UI** — contracts with revision history and diffs, effective policy *with the source layer shown per field*, registrations with leases and credits, calls with attempt timelines and cancel, dedup lookup, nodes, audit. Server-rendered, embedded, no SPA, no external assets.
- **`ostrel ctl` and a REST Admin API** — list and inspect everything, cancel one call or a filtered bulk, force-deregister, check and push contracts from CI; device-grant `login` for humans, `OSTREL_TOKEN` for machines; `--output json|yaml` for scripts.
- **An MCP endpoint** — your AI agents operate the cluster through the same audited, role-checked Admin API: read-only by default, every tool call audited.
- **An HTTP + SSE edge for everyone else** — browsers and external clients call ops with plain `POST` and JSON, follow progress over SSE, long-poll with `Prefer: wait`, or go async with `Prefer: respond-async`; CORS and problem+json included.

## 🧭 How Ostrel compares

Honest shorthand: ✓ designed-in · ◐ partially / with effort · ✗ not what it does.

| | Ostrel | gRPC + mesh | NATS req-reply | Temporal | API gateway |
|---|:---:|:---:|:---:|:---:|:---:|
| Callers address names, not hosts | ✓ | ✗ | ✓ | ✓ | ◐ |
| Typed contracts, validated payloads | ✓ | ◐ | ✗ | ✗ | ◐ |
| Policy declared in the contract, enforced centrally | ✓ | ✗ | ✗ | ◐ | ◐ |
| Calls survive node restarts & redeploys | ✓ | ✗ | ✗ | ✓ | ✗ |
| At-least-once + lease redelivery + dedup | ✓ | ✗ | ✗ | ✓ | ✗ |
| Detach / re-attach to a running call, live progress | ✓ | ✗ | ✗ | ✓ | ✗ |
| Handlers are plain functions (no workflow model) | ✓ | ✓ | ✓ | ✗ | ✓ |
| Built-in OAuth2 AS + OIDC + per-op CEL authz | ✓ | ✗ | ◐ | ✗ | ◐ |
| Broadcast with ALL / FIRST_OK / QUORUM | ✓ | ✗ | ◐ | ✗ | ✗ |
| Streams with credit-based backpressure | ✓ | ✓ | ✗ | ✗ | ✗ |
| Pub/sub topics & event log | ✗ | ✗ | ✓ | ✗ | ✗ |
| Single stateless binary to operate | ✓ | ✗ | ✓ | ✗ | ◐ |

<details><summary><b>How is Ostrel different from gRPC with a load balancer or service mesh?</b></summary>

gRPC is a transport with contracts; the reliability layer is still yours to build, per client, per language. A mesh adds connection-level retries and mTLS but knows nothing about your operations: it cannot deduplicate a payment, redeliver a dropped job to another instance, or keep a 45-minute call alive through a redeploy. Ostrel operates at the *call* level: the contract names the semantics and the gateway owns them.

</details>

<details><summary><b>How is Ostrel different from NATS request-reply?</b></summary>

NATS has superb location transparency, but its request-reply is at-most-once over untyped bytes: no schemas, no validation, no declared errors, no retry or dedup policy, no durable calls, and auth is deployment-wide rather than per operation. Ostrel trades that generality for contract-first RPC with delivery guarantees. Need pub/sub topics too? Run both — Ostrel deliberately isn't a message bus.

</details>

<details><summary><b>How is Ostrel different from Temporal?</b></summary>

Temporal makes multi-step *workflows* durable and asks you to restructure logic into deterministic workflow code. Ostrel makes single *calls* durable — attach/detach, progress, cancellation, redelivery — while your Handler stays an ordinary function. Sagas and human tasks are Temporal's job; reliable RPC rarely needs a workflow engine. They compose fine.

</details>

<details><summary><b>How is Ostrel different from Kong or Envoy?</b></summary>

Those manage the north-south edge: HTTP routing, API keys, rate limits for traffic entering your system. Ostrel is the east-west fabric between your own services, with semantics no gateway has — delivery guarantees, idempotent dedup, broadcast with quorums, durable long-running calls — while still offering a public HTTP + SSE edge of its own.

</details>

<details><summary><b>When should I <i>not</i> use Ostrel?</b></summary>

You need pub/sub (topics, fan-out, replayable logs) → Kafka or NATS JetStream. You need exactly-once execution — nobody honestly provides it; Ostrel gives at-least-once plus idempotency and reports `executed: UNKNOWN` when that is the truth. You need multi-step orchestration → Temporal. Your streams must resume after a broken connection — an interrupted Ostrel stream ends `STREAM_INTERRUPTED` and a new call starts a new stream.

</details>

## 📊 Benchmarks

Measured on real deployments and published with the full methodology — hardware, versions, commands, and what a run did *not* demonstrate. Latest record: the 2×2 matrix (node architecture × Backend instance type) rerun on v0.2.2, on AWS — three 2-vCPU nodes sharing one ElastiCache Valkey, 5 runs per benchmark. Numbers below are from the x86 + `cache.m7g.large` cell, median over 5 runs; a full call includes the Responder's work, not only Ostrel's addition.

| Scenario | p50 | p99 | Rate |
|---|---|---|---|
| Unary call, 1 in flight | 4.9 ms | 6.9 ms | ~203 calls/s |
| Unary call, 64 in flight | 63 ms | 81 ms | ~1,000 calls/s cluster-wide |
| Server-stream, time between items | 0.5 ms | 2.5 ms | ~1,580 items/s per stream |
| Broadcast branch read, up to 32 branches | <1 ms | ~1.0 ms | — |

What the run actually measured: the Backend's single engine thread saturated first (99.5–99.9 % engine CPU) while the nodes stayed nearly idle — so these are the *Backend's* ceiling, not the nodes'. Swapping node architecture (x86 ↔ arm) moved results ≤5 %; the Backend's instance type was the whole story (~1.5×). Two runs, v0.2.0 and v0.2.2, agree within a few percent on every scripted path. The 20k-connections-per-node target was not demonstrated in either run and is tracked as a defect; v0.2.2 instruments that failure end to end. Raw records: [docs/benchmarks/aws-2026-12-23.md](docs/benchmarks/aws-2026-12-23.md) (v0.2.2, latest) and [docs/benchmarks/aws-2026-12-22.md](docs/benchmarks/aws-2026-12-22.md) (v0.2.0) — every number, every failure, nothing cherry-picked. The harness is in-repo ([`ostrel-bench`](crates/ostrel-bench)): rerun it yourself.

## 📦 SDKs

| Language | Package | Install | Test kit |
|---|---|---|---|
| Rust | `ostrel-sdk` | `cargo add ostrel-sdk` | in-process node, manual clock |
| Java (21+) | `io.github.naharoo:ostrel-sdk` | Maven Central | Testcontainers |
| TypeScript (Node 22+) | `@naharoo/ostrel-sdk` | `npm i @naharoo/ostrel-sdk` | docker-based |
| Python (3.11+) | `ostrel` | `pip install ostrel` | Testcontainers |

The generated stubs make the contract's guarantees visible in the type system — and retries, reconnects and re-attach never appear in your code:

```rust
match orders.create(request).await {
    Ok(response) => { /* typed response */ }
    Err(CallError::App(e)) => match e.error() {
        // declared errors, as a typed union
        OrdersCreateError::InsufficientStock(stock) => { /* ... */ }
        OrdersCreateError::OrderAlreadyExists(_) => { /* ... */ }
    },
    Err(CallError::Ostrel(failure)) => {
        // outcome code, attempts, and executed: YES / NO / UNKNOWN
    }
}
```

## 🤖 Use Ostrel with your coding agent

Two agent skills teach your coding agent Ostrel. [`ostrel-ops`](skills/ostrel-ops/SKILL.md) deploys, configures, upgrades and operates a cluster: Kubernetes or any other platform, the node configuration, Redis, Valkey or Postgres, auth, TLS, migrations and `ostrel ctl`. [`ostrel-clients`](skills/ostrel-clients/SKILL.md) writes contracts and applications: the `ostrel.op` policy options, `contract check` and `push`, code generation, the four SDKs and the plain HTTP edge. Both read, check and generate freely and ask before they change anything live.

```sh
npx skills add naharoo/ostrel
```

This installs both into Claude Code, OpenCode, Codex, Cursor, Gemini CLI, Copilot and other agents; add `--skill ostrel-ops` or `--skill ostrel-clients` to take one.

<details>
<summary>Other ways to install</summary>

- GitHub CLI: `gh skill install naharoo/ostrel`
- Codex, one skill at a time:
  `$skill-installer install https://github.com/naharoo/ostrel/tree/master/skills/ostrel-ops` and
  `$skill-installer install https://github.com/naharoo/ostrel/tree/master/skills/ostrel-clients`
- By hand: copy `skills/ostrel-ops` and `skills/ostrel-clients` into your agent's skills directory: `.agents/skills/` for most agents, `.claude/skills/` for Claude Code.

</details>

Each skill is written for one release and tells the agent to check the version you run. They are documentation like any other here, so a change to what they describe updates them in the same change ([AGENTS.md](AGENTS.md)).

## Documentation

Start with the [user guide](docs/guide/README.md): the [feature set](docs/guide/features.md), [deployment strategies](docs/guide/deployment.md), [operating a cluster](docs/guide/operations.md), [the web UI and MCP](docs/guide/ui.md), [connecting clients](docs/guide/connecting.md), and [contracts, calling and serving operations](docs/guide/contracts.md) in Rust.

- [Specification](docs/spec/README.md) — what Ostrel does, normatively.
- [Glossary](docs/GLOSSARY.md) — the ubiquitous language.
- [Architecture decisions](docs/adr/README.md) — every product and implementation decision.
- [Architecture](docs/ARCHITECTURE.md) — crates, layers and the dependency rule.
- [Benchmarks](docs/benchmarks) — measured records, methodology included.
- [Testing](docs/TESTING.md) and [code style](docs/CODESTYLE.md) — how code is written here.
- [Deferred work](docs/DEFERRED.md) — what was left out on purpose, and who takes it, tracked as GitHub issues labelled `deferred`.
- [Implementation record](docs/milestones/README.md) — how the work was planned and delivered.

## Development

Prerequisites: [rustup](https://rustup.rs) (the toolchain in `rust-toolchain.toml` is installed automatically), [just](https://github.com/casey/just), [cargo-nextest](https://nexte.st), [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), and Docker for the Redis-, Postgres- and end-to-end tests.

```sh
just            # list recipes
just ready      # the full gate: format, lints, architecture check, tests, docs, dependency policy
just test       # unit, integration and conformance tests
just e2e        # end-to-end tests (Docker)
```

Contributors and coding agents follow [AGENTS.md](AGENTS.md). Questions and bug reports are welcome in the [issue tracker](https://github.com/naharoo/ostrel/issues).

## License

[Apache License 2.0](LICENSE).
