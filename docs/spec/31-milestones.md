# 31. Milestones & acceptance criteria

Each milestone ends with: all tests green, docs updated, an end-to-end demo script in `examples/`. Milestones are delivered as work packages described in [`docs/milestones/`](../milestones/README.md) ([ADR 0040](../adr/0040-delivery-workflow.md)); acceptance tests live in `crates/ostrel-e2e`.

## M1 — Core loop (Rust only)
Scope: config system & `config check`; registry (push/check, revisions, options parsing, semantic rules, breaking checks, ownership, servability) and `ostrel contract`; in-memory and Redis backends with the conformance suite (subset relevant to M1); gRPC edge: `Invoke`/`Attach`/`Cancel`/`GetCall`/`Session` for request-response, unicast, at-most-once; outcomes; deadlines; cancel (all forms); re-attach; reapers & sweepers; Client auth (token endpoint, federation, client_secret, signing keys); CEL engine, `authz.call/serve/cancel`; Rust SDK runtime + Rust codegen; `ostrel dev`; probes, logs, basic metrics, tracing propagation.
Acceptance: (1) a Rust caller calls a Rust responder through 3 nodes on Redis; (2) killing the caller's node mid-call (30 min op with fake clock / 2 min real) → result still delivered via re-attach; (3) killing the responder's node → responder resumes, result delivered; (4) killing the responder process → `RESPONDER_LOST` within `lease_ttl` + reaper interval; (5) cancel before claim yields `executed: NO`; (6) conformance suite passes on both backends; (7) a breaking contract push is rejected.

## M2 — Reliability semantics
Scope: `AT_LEAST_ONCE` + redelivery; idempotency & dedup (all [§14](14-idempotency-dedup.md) rules); retries & backoff & safety rules; attempt timeouts; broadcast + collect policies; quotas (rate, concurrency, exact & local); responder capacity & `group_max_in_flight`; `OVERLOADED`; `wait_for_responder` (both modes); `progress_interval`; registration ownership on resume (the owning Client recorded on the registration, so a resume naming another instance's `reg_id` is refused, [§18.2](18-responders.md)).
Acceptance: chaos tests (random node/responder kills, notification drops) show: no lost ALO calls before deadline; duplicates with the same key never start a second execution while the first is in flight (with `stop_grace` unset; with it set, only after `stop_grace`); quotas exact under concurrency (±0 for exact mode); collect policies correct.

## M3 — Streaming (Rust only)
Scope: decided first, each as an ADR: span ids stored or derived ([§28.1](28-observability.md)), whether the `CallHeader` payload is item 1 of a stream and counts against the grant, the byte side of the initial grant, and who numbers a half-close; request-stream, stream-request and channel over the gRPC edge; credits, sequence numbers, item limits and per-item validation, half-close, idle timeouts, the call deadline delivered to both sides, a caller's detach or disconnect cancelling the stream; `STREAM_INTERRUPTED` when the node carrying a stream is lost and when a draining node's `node.stream_drain_grace` runs out; the Backend's stream methods and the stream sweep on both adapters; the Rust SDK's caller and responder streaming APIs, Rust codegen for the three patterns and the runtime version check a stub declares; capability negotiation (the node reads the caller's capabilities and `Hello.protocol`, both sides gate features on them, `streams` is a capability); `ostrel_stream_items_total`.
Acceptance: (1) a Rust caller and a Rust responder complete each of the three patterns through 3 nodes on Redis; (2) a slow consumer bounds backend memory to the window, on both backends; (3) killing the node that carries a stream ends both sides `STREAM_INTERRUPTED` within `lease_ttl` + reaper interval; (4) a stream with no traffic ends at its idle timeout, and a draining node ends its streams after `node.stream_drain_grace`; (5) a caller that does not list `streams` is refused a streaming op and its unary calls still work; (6) the conformance suite passes on both backends, with only the crypto and audit codes (F69, F70) not run.
Not in M3: the Java, TypeScript and Python SDKs and the mixed-version matrix ([the last milestone](#polyglot-sdks-the-last-milestone)); request-stream over SSE; encryption of stream items; emitting spans and OTLP export (only the span id decision is made here).

## M4 — External edge & users
Scope: HTTP+SSE listener (request-response, broadcast, request-stream, async calls, call resources, problem+json, JSON transcoding); User auth (issuers, JWKS cache, attribute mappings); tenancy; visibility labels & servability; custom metadata; CORS option.
Acceptance: the same op callable via gRPC and HTTP with identical dedup behaviour (equal request hashes); public listener without client auth works with user tokens; ops not exposed are 404.

## M5 — Control plane & security
Scope: Admin API, UI, CLI, MCP with Control auth & roles; payload encryption (static, then aws-kms) with DEK lifecycle; audit log; `private_key_jwt`; payload inspection; full metrics set.
Acceptance: UI shows effective policy sources; payload view audited; KMS calls per node bounded by DEK rotation (verified with a KMS mock); disabling a tenant key makes only that tenant's payloads unreadable, within the bound stated in [§27.3](27-payload-encryption.md) (`dek_cache.ttl`).

## Polyglot SDKs (the last milestone)
Moved out of M3 ([ADR 0133](../adr/0133-the-roadmap-after-m2-rescoped.md)); it follows every other milestone, and is numbered when the milestones before it are rescoped.
Scope: Java, TypeScript, Python runtimes + codegen + test kits; the support window hardened (mixed-version test matrix).
Acceptance: cross-language matrix (each SDK as caller × each SDK as responder) passes for all patterns; mixed SDK versions interoperate.

## Performance targets (all milestones)

Non-binding, not a CI gate ([ADR 0028](../adr/0028-performance-targets.md)): ≤ 5 ms p99 added latency per unary call in-cluster with Redis; ≥ 5 000 unary calls/s per 2-vCPU node; ≥ 20 000 concurrent connections per node. A benchmark harness exists from M2 onward and also runs against a resource-constrained Redis comparable to AWS ElastiCache `cache.t4g.medium` (2 vCPU, ~3 GiB memory), e.g. a container with matching CPU and memory limits, to validate behaviour and sizing guidance on small instances.
