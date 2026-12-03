# Ostrel — Decisions Ledger (ground truth from the design conversation)

This ledger records what the product owner explicitly decided or accepted during the design interview. The spec MUST be consistent with every item. Items not in this ledger are "spec defaults" chosen by the spec author and must be marked as such in the spec.

## Product & scope
- L1. Name: **Ostrel**. A Rust application acting as an RPC gateway/router: clients (callers and responders) hold durable connections to Ostrel; callers invoke registered operations without knowing who serves them.
- L2. SDKs: Rust, Java, TypeScript (Node, server-only — no browsers for gRPC), Python.
- L3. Topics / pub-sub are OUT of scope ("this is an RPC lib").
- L4. Backends in scope now: **in-memory** and **Redis** only. NATS out of scope for now (design must allow future backends incl. Postgres and NATS).
- L5. No Helm chart in this version.
- L6. Codebase: Cargo monorepo (workspace) with many crates; output is ONE binary run with different subcommands for different modes.

## Ubiquitous language (accepted)
- L7. Ostrel / Node / Cluster; **Backend** is ONE concept (no Broker/Store split); adapters declare capabilities. Listener / Edge; Registry.
- L8. Client; **Caller**; **Responder** (NOT provider/server/callee); Handler; Principal.
- L9. Contract; Service; Operation (op); **Exchange Pattern** with values **request-response, request-stream, stream-request, channel** (RSocket style); Op Policy.
- L10. Group; Registration; Lease; heartbeats; Dispatch = **Unicast | Broadcast** (not "scatter"); Collect Policy.
- L11. Call (call_id, Deadline); Invocation; Attempt; Retry (policy-driven) vs Redelivery (lease lost, at-least-once); Outcome; Attach/Re-attach; Idempotency Key, Dedup Scope, Dedup Window, Dedup Record.
- L12. Auth surfaces named **Client auth**, **User auth** (on-behalf-of), **Control auth**. Admin API + UI + CLI + MCP collectively = **Control plane**; calls = data plane.

## IDL & contracts
- L13. IDL = **protobuf** (`service`/`rpc`/`stream` syntax) + Ostrel custom options; NOT gRPC codegen. Own codegen plugin generates service stubs only; standard protobuf message codegen per language is reused.
- L14. Major version in protobuf package (`acme.orders.v1`); OpId e.g. `acme.orders.v1.Orders/Create`; breaking change = new package, served side by side.
- L15. Within a major: only compatible changes; registry rejects breaking changes (buf-style rules, wire + JSON); each accepted change = new revision (number + content hash).
- L16. Mixed revisions interoperate; gateway validates against latest revision.
- L17. Policy changes apply to new calls only; each call snapshots its Op Policy at creation.
- L18. Contracts registered by **CI** via admin API with a dry-run `check`; responders send compiled descriptor hash on registration; incompatible responders rejected.
- L19. Ops can be deprecated (callers get warning header); removal only when nothing registered to serve it.
- L20. Unit of registration = one protobuf package pushed as FileDescriptorSet incl. dependencies; each contract revision has its own descriptor pool.
- L21. Contracts stored in the backend; nodes cache in memory; changes picked up live via notifications with polling fallback; no restart for contract changes.
- L22. Push authorization: package-prefix ownership mapped to owners in cluster config; CI authenticates via Control auth (e.g. GitHub/GitLab OIDC).
- L23. `contract check` runs all push checks: compile, option validation, CEL type-check, caps, breaking-change, servability.
- L24. Deploy order: push contract → deploy responders → deploy callers. Unknown fields: protobuf passes through; JSON rejects by default with per-op option to ignore.
- L25. Rollback = new revision; breaking rollback requires admin `--force`, audited. Keep last N revisions. Delete contract requires no live registrations and no in-flight calls.
- L26. Registration-time validation of IDL (caps not exceeded, idempotency field exists & scalar, AT_LEAST_ONCE only on unary, option consistency, backward compatibility, etc.).

## Delivery, outcomes, retries
- L27. Delivery guarantee is **per-operation** in the IDL: `AT_MOST_ONCE` (default, all exchange patterns) and `AT_LEAST_ONCE` (unary/request-response only). No exactly-once.
- L28. AT_LEAST_ONCE: invocation pending until a responder acks a result; on responder lease expiry another member of the **same group** gets it; caller deadline caps everything; first reply wins (dedupe replies by call_id); handlers receive idempotency key and attempt number.
- L29. AT_LEAST_ONCE must have an idempotency key; IDL option points at a request field (e.g. `idempotency_key: "order_id"`); generated stub refuses to send without it; caller-supplied header is a fallback only for ops that don't declare a field.
- L30. `wait_for_responder` timeout option on every op, both modes, default 0 (fail fast). At-most-once waits in gateway memory; at-least-once waits in backend. Any wait has a configurable timeout.
- L31. Outcomes (Responder naming): `OK`; `APP_ERROR` (retryable flag set by responder; retryable = handler vouches no side effects → key released, retry allowed even for at-most-once; non-retryable cached); `REJECTED` (before dispatch; no dedup record; never retried); `THROTTLED` (no dedup record; retry w/ backoff); `NO_RESPONDERS` (release key; always retry-safe); `RESPONDER_LOST` (lease expired; unknown; release; redelivery for ALO only); `RESPONDER_FAILED` (handler threw/crashed while process alive, or reply failed schema validation; unknown effects; same rules as LOST); `DEADLINE_EXCEEDED`; `CANCELLED`; `STREAM_INTERRUPTED` (node died under either side of a stream); `OVERLOADED` (all responders in target group at capacity after waiting; retry-safe); `INCOMPLETE` (broadcast call-level when collect policy not satisfied); `IDEMPOTENCY_CONFLICT` (same key different payload); `RESULT_EXPIRED` (late duplicate whose result was too large to cache).
- L32. DEADLINE_EXCEEDED: Ostrel sends cancel; dedup record stays in-flight until responder finishes, acks cancel, or loses lease; duplicate arriving meanwhile attaches to running invocation with its own new deadline; late OK result cached.
- L33. CANCELLED: handled like DEADLINE_EXCEEDED (hold until responder ack then release); never retried. CANCELLED carries `executed: NO | UNKNOWN`.
- L34. Uncaught exception in live process → SDK reports `RESPONDER_FAILED`; process death → heartbeats stop → after lease → `RESPONDER_LOST`. Dropped connection alone is not death.
- L35. Retry policy (Op Policy; global defaults overridable per op): `max_attempts`, `backoff {initial_ms, multiplier, max_ms, jitter}`, `retry_on [...]`, `prefer_different_provider/responder`, optional `attempt_timeout_ms`; `timeout` is overall call deadline; all attempts fit inside call deadline; never start an attempt that can't finish in time.
- L36. Safety rule (registry-enforced): AT_MOST_ONCE ops may only `retry_on` {NO_RESPONDERS, THROTTLED, APP_ERROR_RETRYABLE} (+ OVERLOADED added later as retry-safe); PROVIDER/RESPONDER_LOST and RESPONDER_FAILED only for AT_LEAST_ONCE.
- L37. Retries only for request-response; retry keeps same call_id and idempotency key; handlers see `attempt: n`.

## Dedup (Ostrel-side idempotency)
- L38. Ostrel won't call responders again for a known idempotency key (op marked idempotent, key present) within a configurable window; all configurable.
- L39. Key scope `(op, tenant or principal, key)`; scope claim chosen in IDL.
- L40. Duplicate while original running → attaches to the same in-flight call.
- L41. Same key different payload → `IDEMPOTENCY_CONFLICT`; store request hash.
- L42. `idempotency_window` global default + per-op override; registration rejects window shorter than op timeout.
- L43. `max_cached_result_bytes` (global + per op); too large → key still dedups but late duplicate gets `RESULT_EXPIRED`.
- L44. Dedup is request-response only (streams can't replay).
- L45. Dedup storage in the backend (atomic SET-NX-like claim mapping key → call_id in Redis).
- L46. Caveat accepted: dedup does not remove need for idempotent handlers under ALO redelivery.

## Broadcast
- L47. Dispatch fixed per op in IDL (UNICAST|BROADCAST); callers don't choose.
- L48. Unicast group selection `ANY` (default, random among live groups) | `PREFERRED [g1,g2]` | `TARGETED` (call must name a group). TARGETED can be derived from tenant for tenant-pinned responders.
- L49. Broadcast reaches a membership snapshot at dispatch; zero groups → NO_RESPONDERS.
- L50. Only request-response ops can broadcast.
- L51. Caller receives stream of branch results tagged with group & per-branch outcome; SDK `collect()` helper.
- L52. Collect policy: `ALL`, `FIRST_OK` (cancel rest), `QUORUM(n)` (cancel rest). Cancellation is cooperative/optional — responders may ignore it.
- L53. Each branch retried independently.
- L54. Call-level outcome OK if collect policy satisfied else INCOMPLETE; branch outcomes always returned.
- L55. Dedup covers whole broadcast (caches full set of branch results).

## Streaming
- L56. Streaming ops in scope: all four exchange patterns. Streaming = AT_MOST_ONCE only.
- L57. Per-direction stream channel in backend keyed by call_id (Redis stream key per direction, bounded); not pub/sub.
- L58. In-order per direction with sequence numbers; gap → stream broken.
- L59. Credit-based flow control end to end (like RSocket REQUEST_N); window in Op Policy (default 64 items + byte limit).
- L60. `timeout` (max total, can be hours, capped) + `idle_timeout`.
- L61. `max_item_bytes`, optional `max_items`; every item validated (per-op option to disable).
- L62. Half-close supported; error mid-stream → final frame with outcome; delivered items stay delivered; cancellation propagated.
- L63. No retries, no re-attach, no dedup, no broadcast for streams.
- L64. Same-node in-memory bypass optimization deferred.

## Cancel
- L65. Explicit cancel operation: gRPC `Cancel(call_id)`, HTTP `POST /v1/calls/{call_id}:cancel`, cancel by `(op, idempotency_key)`, bulk cancel in Control plane.
- L66. Cancel is idempotent (finished call → returns final outcome). Cancel before dispatch is guaranteed (executed NO).
- L67. Detach (or dropping connection) = stop waiting only; explicit cancel stops call for everyone attached.
- L68. `authz.cancel` CEL rule per op; default same dedup scope as original call; Control-plane operators can always cancel.
- L69. Cancel carries `reason` passed to responder, audit log, trace.
- L70. Cancel addressed to the call through the backend (CANCEL_REQUESTED in call record); fast path notify node holding responder connection; guaranteed path via heartbeat acks carrying call state; every node runs a deadline reaper claiming expired call records atomically.

## Clustering & state
- L71. Stateless pods: k8s Deployment + HPA; nodes hold only live connections; backend is shared brain; no gossip/consensus.
- L72. Backend adapter is used for state as well as brokering; state backend configurable (not always Redis).
- L73. In-memory backend = exactly one replica, dev/tests only.
- L74. Calls addressed by call_id; call state + result in backend with TTL; responders whose node dies reconnect to any node and submit result with call_id; callers re-attach by call_id (SDK transparent).
- L75. Responder heartbeats per in-flight call (e.g. every 10s); stop → RESPONDER_LOST after grace (or redelivery for ALO).
- L76. Drain on SIGTERM: stop accepting, tell clients to move (GOAWAY / SSE reconnect event), exit; in-flight unary calls carry on via re-attach.
- L77. Re-attach only for unary; streams break on gateway loss.
- L78. Long-running ops (e.g. 30 min+) MUST be supported by transport/backend/edge; configured via op timeout in IDL. Keepalives at every layer; Linkerd/ingress timeouts above max op timeout.
- L79. Expiry design for backends without TTL: explicit `expires_at` on every expiring record; lazy expiry on read; active expiry via reapers over expiry index with atomic claims (Redis sorted set; Postgres indexed column + SKIP LOCKED); passive cleanup via backend `sweep(kind, batch)` (native TTL just optimization; capability `native_expiry`); time from backend clock (Lua `TIME`, Postgres `now()`); wake-ups via notify capability with polling fallback; conformance suite on controllable clock.
- L80. Backend trait = semantic, atomic operations (one atomic state transition per method), not low-level primitives. Rules: atomic & idempotent where retried; core owns policy, backend owns state (never interprets CEL/retries/timeouts); notifications are hints never truth; capabilities degrade gracefully, never change semantics; conformance suite is the contract with injected clock & fault injection.
- L81. Trait method set (as proposed): capabilities, now, put_revision, contracts, node_heartbeat, register, renew, deregister, members, admit (atomic quotas + dedup claim + call record → Admitted|Attached|Conflict|Throttled), dispatch(Target Group|Broadcast(snapshot)), claim_invocations(reg, credits) (pull; assigns + leases), complete (first-wins, frees quota), progress (returns cancel flag), cancel(CallSelector, reason), call(id), append/read (streams), claim_expired(kind,batch), sweep(kind,batch), subscribe/notify.

## Config
- L82. All op-applicable configs configurable both globally (cluster) and per op. Layers: built-in defaults → cluster config (ConfigMap file, restart required) → per-op IDL options. Cluster config can set hard caps (e.g. max_timeout); op exceeding a cap is rejected at registration, not clamped. IDL/registry changes live, no restart.
- L83. Callers can only tighten Op Policy (shorter timeout, fewer retries); longer values clamped to policy.
- L84. Contract holds op-wide settings (exchange pattern, dispatch, delivery, timeout, idempotency, dedup window, retry, errors, authz, visibility, group selection, collect, wait_for_responder, stream limits, progress_interval, caller quotas). Responder app holds instance settings: capacity (credits), group membership, which ops it serves (subset allowed), drain timeout, instance labels (version, zone, node). Cluster config: lease TTL & heartbeat interval, caps on responder settings (e.g. max_capacity_per_session). Responder settings only narrow; validated against caps at registration.
- L85. `group_max_in_flight` per-group concurrency limit: in Op Policy, per-group override in cluster config; enforced like a concurrency quota.

## Edge
- L86. Edge transports are pluggable; multiple listeners run simultaneously (e.g. gRPC internal + HTTP+SSE external), each with own config (port, TLS, auth policy).
- L87. gRPC listener exposes Ostrel's own fixed gateway service: `Invoke` (bidi, one per call, every exchange pattern; first frame = call header), `Attach(call_id)`, `Session` (bidi, one per responder process: registrations, invocations, results, heartbeats, cancels, credits, re-auth). Payloads opaque bytes + type name.
- L88. HTTP+SSE listener: request-response `POST /v1/ops/{pkg.Service}/{Method}` JSON (proto3 JSON transcoded by Ostrel via descriptors; `application/x-protobuf` also accepted); `Prefer: respond-async` → 202 + `Location: /v1/calls/{call_id}`; poll GET or SSE `GET …/events`; request-stream via `Accept: text/event-stream` (event per item, `id`=seq, final event outcome; backpressure via TCP); broadcast as SSE of branch results or collected JSON array; stream-request and channel NOT on HTTP in v1; errors map to HTTP status + RFC 9457 problem+json with outcome code.
- L89. Visibility labels in IDL `expose = ["internal","public"]`, default `["internal"]`; listeners declare labels served and required identities (`require_client_auth: false` on public listener allowed); registry rejects public ops whose exchange pattern isn't supported by any listener serving `public`.
- L90. Callers are server-side only; Linkerd service mesh does gRPC routing & per-request LB in k8s.

## Auth
- L91. Three auth surfaces, all OIDC: Client auth (Ostrel = authorization server), User auth (Ostrel = resource server, JWKS in config), Control auth (Ostrel = resource server).
- L92. Two identities per call: client identity (JWT at connect) + optional on-behalf-of user JWT per call.
- L93. User auth: per-issuer config (issuer, jwks_uri, audiences, clock skew); JWKS cached, refreshed, refetch on unknown kid rate-limited; CEL attribute mappings normalize claims into a common attribute set (subject, tenant, roles…) usable by authz, dedup scope, quotas, routing, audit, trace/log attrs (opt-in, PII), forwarding to responders. Control auth can use same mapping for roles.
- L94. Authorization rules in CEL in IDL options; can read request fields; compiled/type-checked at registration; cluster config supplies defaults (e.g. deny if no rule).
- L95. `authz.serve` rule for responders (who may register for op and in which groups; `group` available).
- L96. Responders receive verified claims/attributes of both identities by default, not raw tokens; raw token forwarding opt-in per op (`forward_token: true`).
- L97. Control plane roles: viewer, operator (cancel calls, manage registrations), admin (contracts, policies); OIDC login with claim → role mapping.
- L98. Client auth: client credentials grant only (no refresh tokens; SDK re-requests); token endpoint + discovery (`/.well-known/openid-configuration`, `jwks.json`).
- L99. Client auth methods v1: generic **federated client assertions (RFC 7523)** with trusted external issuers + CEL mapping claims → client_id (k8s ServiceAccount federation is a documented preset; projected token with `audience: ostrel`; RBAC note); `private_key_jwt`; `client_secret` (argon2 hash). mTLS deferred.
- L100. Access tokens short-lived JWT (default 15 min, configurable), carry client_id + client labels (`client.*` in CEL).
- L101. Client registry defined in ConfigMap file (no raw secrets; secret hash or env ref); restart to change; UI overrides later.
- L102. Signing keys provided via env var (mounted from k8s Secret) plus `_FILE` variant; multiple keys: `active` + `verify_only`; documented rotation procedure.
- L103. Token validation checks client registry (present & enabled) on every connect and re-auth; disabling + restart rejects still-valid tokens; no separate revocation mechanism.
- L104. Long-lived connections re-authenticate before token expiry, else closed; in-flight calls not killed.
- L105. Multi-tenancy: single backend; tenant is an extracted attribute from JWT(s) (configurable CEL, e.g. user tenant falling back to client label); no per-tenant backends; no `tenant: "*"`. Responders not tenant-bound.

## Quotas & capacity
- L106. Caller quotas in cluster config and Op Policy keyed by CEL expression (tenant, client.id, user.subject); stackable; rate (GCRA token bucket) and concurrency (max in-flight per key).
- L107. Checked at admission after auth & validation, before dedup claim; rejection = THROTTLED with retry_after hint + RateLimit/Retry-After headers on HTTP.
- L108. Exact limits by default enforced in backend; concurrency slots tied to call records with expires_at; opt-in local mode (limit ÷ node count).
- L109. Responder capacity = pull model: invocation credits on Session; Ostrel only dispatches to responders with credits; same credit concept as streams.
- L110. All responders at capacity → wait up to `wait_for_responder`, then `OVERLOADED` (retry-safe; nothing ran).

## SDK
- L111. Two layers: core client (connection, client auth with k8s federation default reading projected token, token refresh, reconnect, Session, heartbeats, credits, transparent re-attach) + generated stubs (typed caller client per service; handler interface per service).
- L112. Typed application errors declared in IDL (`errors = [...]`), typed error union per op, `.retryable()`; undeclared errors → RESPONDER_FAILED.
- L113. Handler ctx: call_id, attempt, idempotency_key, deadline, client & user attributes, trace context, cancellation signal.
- L114. Opt-in `progress_interval`: handler must call `ctx.progress()` (optional percent/message) else RESPONDER_FAILED; progress visible to callers and UI.
- L115. Streams use language async iterators; credits automatic.
- L116. `start()` → CallHandle (call_id, result(), cancel(), detach()); `attach(call_id)`; broadcast = stream of branch results + `collect()`.
- L117. Language idioms: Rust tokio/Streams; Java 21+ blocking API on virtual threads + CompletableFuture variant, no reactive framework; TS Node 20+ Promise/AsyncIterable; Python 3.10+ asyncio + thin sync wrapper.
- L118. Test kit per SDK against in-process `ostrel dev` (Rust) or a container.
- L119. SDK/gateway compatibility: gateway protocol `ostrel.gateway.v1` follows contract rules (v2 side by side); capability negotiation on connect; support window last N minors (e.g. 4); clients below window warned, older refused; SDK version visible per client in Control plane; codegen output declares required runtime version and fails fast.

## Deployment & binary
- L120. One Deployment; control plane on a separate port of the same deployment, exposed separately & internally. No role split needed.
- L121. No CronJobs: housekeeping runs inside every node with atomic claims via backend.
- L122. `ostrel migrate` as k8s Job (Redis: key layout version markers; reserved for Postgres).
- L123. `ostrel dev`: single process, in-memory backend, permissive auth; `serve` with in-memory backend logs warning.
- L124. Subcommands: `serve`, `migrate`, `dev`, `config check`, `ctl …`, `contract check|push`, `keygen`, `secret hash`; busybox-style codegen when invoked as `protoc-gen-ostrel`.
- L125. Redis not deployed by Ostrel.
- L126. Workspace crates (proposed & accepted): ostrel (binary), ostrel-core, ostrel-backend (trait + conformance), ostrel-backend-redis, ostrel-backend-memory, ostrel-registry, ostrel-auth, ostrel-edge-grpc, ostrel-edge-http, ostrel-control (admin API, UI askama+htmx, MCP), ostrel-proto, ostrel-codegen, ostrel-sdk (Rust); `sdks/java`, `sdks/ts`, `sdks/python`.

## Control plane
- L127. Built-in admin UI baked into the Rust binary (no external SPA); server-rendered (askama + htmx) calling its own API; CLI calls the API; MCP endpoint; all share OIDC Control auth.
- L128. UI scope: registry browse/diff/check; live registrations, groups, leases; in-flight calls inspect & cancel; dedup records; effective Op Policy with source layer of each value; cluster config read-only; nodes & health.

## Observability
- L129. W3C Trace Context end to end (traceparent, tracestate, baggage), SDK auto-inject from OTel context, carried in envelope through backend, responder SDK resumes trace; Ostrel spans `call` → `attempt` per invocation, handler span under attempt; OTLP export; retries child spans; attached duplicates get span links.
- L130. Logs carry call_id, op, group, trace_id, **span_id**. Metrics labels only op, group, exchange_pattern, outcome, node — NO trace_id/span_id/call_id; OpenMetrics exemplars optional, off by default.

## Payloads at rest
- L131. Optional payload encryption at rest, global + per op, AES-256-GCM applied by core before backend; metadata Ostrel must read stays plaintext; key provider pluggable: `static` (env/file keys, active + decrypt_only rotation) and `aws-kms` (envelope encryption: GenerateDataKey, wrapped DEKs stored in backend by dek_id, payload header {dek_id, nonce}, DEK cache, rotation by time and count, AAD includes call_id + op, KMS encryption context op + tenant, EKS Pod Identity/IRSA, optional per-tenant master keys for crypto-shredding, wrapped DEKs retained until longest payload retention). Later: GCP KMS, Azure Key Vault, Vault Transit.
- L132. Encryption default off; startup warning if backend connection not TLS.
- L133. `max_request_bytes`/`max_response_bytes` in Op Policy, global default 1 MB; larger → REJECTED at edge; no large-blob offload.
- L134. Minimize retention: payloads deleted ASAP; call records may be retained longer than payloads.
- L135. Payload visibility in Control plane: admin only + per-op `inspectable: true`; payload views audit-logged.
- L136. Logs and traces never include payloads by default; per-op opt-in debug payload logging, off by default.

## Milestones (accepted)
- L137. M1 Core loop (Rust only): contracts/registry/options/revisions; in-memory + Redis backends + conformance suite; gRPC edge request-response unicast at-most-once; outcomes, deadlines, cancel, re-attach, reapers; client auth (federation + client_secret) + CEL authz; Rust SDK + codegen + `ostrel dev`.
- M2 Reliability: at-least-once, redelivery, dedup, retries; broadcast + collect; quotas, capacity, group_max_in_flight, OVERLOADED; progress_interval.
- M3 Streaming + other SDKs: four exchange patterns with credits; Java/TS/Python SDKs + codegen + test kits; capability negotiation hardened.
- M4 External edge & users: HTTP+SSE, async calls, JSON transcoding; User auth attribute mappings, tenant resolution, visibility labels.
- M5 Control plane & security: admin API, UI, CLI, MCP with Control auth; payload encryption (static then KMS); audit log; private_key_jwt.
- L138. Items to fill with sensible defaults (accepted): custom headers caller→responder via allow-listed prefix; audit log events; health/readiness probes; MCP tool set (read-only by default); config file layout; metric names; error-detail sanitization rules.
