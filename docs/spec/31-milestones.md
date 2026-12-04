# 31. Milestones & acceptance criteria

Each milestone ends with: all tests green, docs updated, an end-to-end demo script in `examples/`. Milestones are delivered as work packages described in [`docs/milestones/`](../milestones/README.md) ([ADR 0040](../adr/0040-delivery-workflow.md)); acceptance tests live in `crates/ostrel-e2e`.

## M1 — Core loop (Rust only)
Scope: config system & `config check`; registry (push/check, revisions, options parsing, semantic rules, breaking checks, ownership, servability) and `ostrel contract`; in-memory and Redis backends with the conformance suite (subset relevant to M1); gRPC edge: `Invoke`/`Attach`/`Cancel`/`GetCall`/`Session` for request-response, unicast, at-most-once; outcomes; deadlines; cancel (all forms); re-attach; reapers & sweepers; Client auth (token endpoint, federation, client_secret, signing keys); CEL engine, `authz.call/serve/cancel`; Rust SDK runtime + Rust codegen; `ostrel dev`; probes, logs, basic metrics, tracing propagation.
Acceptance: (1) a Rust caller calls a Rust responder through 3 nodes on Redis; (2) killing the caller's node mid-call (30 min op with fake clock / 2 min real) → result still delivered via re-attach; (3) killing the responder's node → responder resumes, result delivered; (4) killing the responder process → `RESPONDER_LOST` within `lease_ttl` + reaper interval; (5) cancel before claim yields `executed: NO`; (6) conformance suite passes on both backends; (7) a breaking contract push is rejected.

## M2 — Reliability semantics
Scope: `AT_LEAST_ONCE` + redelivery; idempotency & dedup (all [§14](14-idempotency-dedup.md) rules); retries & backoff & safety rules; attempt timeouts; broadcast + collect policies; quotas (rate, concurrency, exact & local); responder capacity & `group_max_in_flight`; `OVERLOADED`; `wait_for_responder` (both modes); `progress_interval`; registration ownership on resume (the owning Client recorded on the registration, so a resume naming another instance's `reg_id` is refused, [§18.2](18-responders.md)).
Acceptance: chaos tests (random node/responder kills, notification drops) show: no lost ALO calls before deadline; duplicates with the same key never start a second execution while the first is in flight (with `stop_grace` unset; with it set, only after `stop_grace`); quotas exact under concurrency (±0 for exact mode); collect policies correct.

## M3 — Streaming & polyglot SDKs
Scope: request-stream, stream-request, channel with credits, idle timeouts, half-close, interruption; Java, TypeScript, Python runtimes + codegen + test kits; capability negotiation & support window hardened (mixed-version test matrix).
Acceptance: a slow consumer bounds backend memory to the window; cross-language matrix (each SDK as caller × each SDK as responder) passes for all patterns; mixed SDK versions interoperate.

## M4 — External edge & users
Scope: HTTP+SSE listener (request-response, broadcast, request-stream, async calls, call resources, problem+json, JSON transcoding); User auth (issuers, JWKS cache, attribute mappings); tenancy; visibility labels & servability; custom metadata; CORS option.
Acceptance: the same op callable via gRPC and HTTP with identical dedup behaviour (equal request hashes); public listener without client auth works with user tokens; ops not exposed are 404.

## M5 — Control plane & security
Scope: Admin API, UI, CLI, MCP with Control auth & roles; payload encryption (static, then aws-kms) with DEK lifecycle; audit log; `private_key_jwt`; payload inspection; full metrics set.
Acceptance: UI shows effective policy sources; payload view audited; KMS calls per node bounded by DEK rotation (verified with a KMS mock); disabling a tenant key makes only that tenant's payloads unreadable, within the bound stated in [§27.3](27-payload-encryption.md) (`dek_cache.ttl`).

## Performance targets (all milestones)

Non-binding, not a CI gate ([ADR 0028](../adr/0028-performance-targets.md)): ≤ 5 ms p99 added latency per unary call in-cluster with Redis; ≥ 5 000 unary calls/s per 2-vCPU node; ≥ 20 000 concurrent connections per node. A benchmark harness exists from M2 onward and also runs against a resource-constrained Redis comparable to AWS ElastiCache `cache.t4g.medium` (2 vCPU, ~3 GiB memory), e.g. a container with matching CPU and memory limits, to validate behaviour and sizing guidance on small instances.
