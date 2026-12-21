# 0014. SDK design

- Status: Accepted. Amended by [0906](0906-the-runtime-floors-are-java-21-node-22-and-python-3-11-and-the-continuous-integration-tests-each-floor.md)
- Date: 2026-12-03

## Context

Most of Ostrel's behaviour reaches users through SDKs in four languages. This decision fixes the SDK layering, the handler context, the call handle API, the idioms per language, testing support and how SDK and gateway versions stay compatible. These items come from the former ledger section "SDK".

## Decision

- **L111.** Two layers: core client (connection, client auth with k8s federation default reading projected token, token refresh, reconnect, Session, heartbeats, credits, transparent re-attach) + generated stubs (typed caller client per service; handler interface per service).
- **L112.** Typed application errors declared in IDL (`errors = [...]`), typed error union per op, `.retryable()`; undeclared errors → RESPONDER_FAILED.
- **L113.** Handler ctx: call_id, attempt, idempotency_key, deadline, client & user attributes, trace context, cancellation signal.
- **L114.** Opt-in `progress_interval`: handler must call `ctx.progress()` (optional percent/message) else RESPONDER_FAILED; progress visible to callers and UI.
- **L115.** Streams use language async iterators; credits automatic.
- **L116.** `start()` → CallHandle (call_id, result(), cancel(), detach()); `attach(call_id)`; broadcast = stream of branch results + `collect()`.
- **L117.** Language idioms: Rust tokio/Streams; Java 21+ blocking API on virtual threads + CompletableFuture variant, no reactive framework; TS Node 20+ Promise/AsyncIterable; Python 3.10+ asyncio + thin sync wrapper.
- **L118.** Test kit per SDK against in-process `ostrel dev` (Rust) or a container.
- **L119.** SDK/gateway compatibility: gateway protocol `ostrel.gateway.v1` follows contract rules (v2 side by side); capability negotiation on connect; support window last N minors (e.g. 4); clients below window warned, older refused; SDK version visible per client in Control plane; codegen output declares required runtime version and fails fast.

## Consequences

- The core client in each language reimplements the same protocol behaviour (auth, Session, credits, re-attach), so cross-SDK conformance must be tested.
- Generated code depends on a minimum runtime version and refuses to run against an older one.
- Undeclared exceptions are reported as `RESPONDER_FAILED`, which pushes contract authors to declare their error types.
- The support window obliges the gateway to keep older protocol minors working for a bounded time.
