# 33. Index of spec defaults and resolved decisions

## 33.1 Notable spec defaults ([SD])

- Ports 7700/7710/7790/9090; drain 30 s; stream drain grace 5 s.
- ID formats: `c_`/`r_`/`n_`/`d_` + UUIDv7.
- Op Policy defaults: timeout 30 s; dedup window 1 h; `max_cached_result_bytes` 256 KiB; `max_redeliveries` 3; backoff 200 ms ×2 → 10 s FULL; stream window 64 items / 1 MiB; `max_item_bytes` 1 MiB; idle timeout 5 m; `result_retention` 15 m.
- Caps ([§7.4](07-configuration.md)) values.
- Additional outcomes `UNAVAILABLE` and `INTERNAL`; detail codes.
- `DISPATCH_CHANGED` treated as breaking; stricter field-type rule than buf.
- Service-level defaults layer `(ostrel.service_defaults)`.
- Collect `QUORUM` early exit.
- AMO waiting in node memory backed by a `WAIT` expiry for node death; ALO `ANY` waiting via an unassigned queue; `claim_grace` 5 s.
- Redis queues as sorted sets + per-invocation hashes (lease tracking lives in call records); stream channels as Redis Streams; `noeviction` required.
- HTTP: 422 for APP_ERROR, 409 for CANCELLED, 502 for INCOMPLETE, auto-async after `max_sync_wait`.
- `Dispatch` watchdog `dispatch_grace` 5 s; ALO waits re-checked every 2 s; application `Keepalive` frames every 30 s; `progress_interval ≥ 5 s`.
- Default dedup scope is per end user (issuer-qualified) when a user identity exists, then tenant, then client; scope expressions cannot reference `request`.
- Non-current attempts keep running after a retry and may still win; a call with a pending outcome completes only when its last stopping attempt ends.
- Redeliveries wait in the backend until the call deadline.
- Broadcast calls never return a bare `DEADLINE_EXCEEDED`; the deadline decides `OK`/`INCOMPLETE`; `decided_outcome` makes the call "finished" for cancel/attach/dedup before cleanup ends.
- ALO `PREFERRED` waits use the unassigned queue restricted to the preferred groups.
- Revision fallback to the latest revision of the same contract if a snapshotted revision was pruned (not built; `DEFERRED.md`).
- Revision retention ([§9.3](09-registry.md), [§19](19-backend-abstraction.md)): a revision stopped being the latest at the push time of the next, is swept at or after the summed bound, the adapters are given the count and the bound at construction, a sweep never moves the contracts sequence (ADRs 0408 to 0411).
- `admit` / `claim_invocations` idempotent by `call_id` / `claim_id`; `UNAVAILABLE` only when the backend provably did not execute admission, otherwise `INTERNAL/BACKEND_AMBIGUOUS`.
- Group concurrency tracked per attempt (sorted set scored by lease expiry); limits resolved per group from a map in the PolicySnapshot.
- Registrations cover ops of exactly one contract.
- KMS `dek_scope: tenant_op` default; DEK rotation 1 h / 2^24 uses.
- SDK support tiers (SUPPORTED/DEPRECATED/unsupported); TS returns union by default.
- Attachments are node-local (no backend record).
- Concurrency slots not taken by dedup attaches; rate quota consumed by every admission.
- MCP: read-only by default, never payloads or pushes.
- Audit log ([§19](19-backend-abstraction.md), [§28.4](28-observability.md)): newest appended first with a position cursor (ADR 0355); what an append refuses and deletes, and that it is not idempotent by id (ADRs 0372, 0370); a listing examines a bounded number of entries per call and may return a short page (ADRs 0371, 0396); one audit log writes the log line and the Backend record (ADR 0357); the Backend append goes through a bounded queue and never delays the request, and the log is finished on every exit of a node (ADRs 0373, 0395); an unverified `control.denied` is stored once per peer address per interval (ADR 0374); an `Authorization` header with no bearer token is audited as `control.denied` (ADR 0360); `node.started` carries the config hash (ADR 0380).
- Tracing export ([§28.1](28-observability.md)): the bounded span queue, its bounds and the flush slice (ADR 0448); the HTTP transport over the workspace `reqwest` (ADR 0449); sampling a started trace from its id (ADR 0450); no exporter and no record read without an endpoint (ADR 0451); `otlp.headers` as `name=value` pairs (ADR 0452); the data-model choices for events, links and status (ADR 0453); the SDK's `ostrel.call` and `ostrel.handle` spans (ADR 0454).
- What the Backend keeps and answers for the node's spans ([§21.3](21-backend-redis.md), [§28.1](28-observability.md)): the sampled flag on the move (ADR 0467); the redelivered flag of an ended attempt (ADR 0468); the dated retries of a branch (ADR 0469); the queueing of an attempt and the end of one nobody claimed (ADRs 0471, 0472); the user attributes the spans show, kept with the call (ADR 0473).
- The sampled gauges ([§28.3](28-observability.md), [§19](19-backend-abstraction.md)): one sampler lease on the Backend that passes to one node at a time (ADR 0491); a fixed interval of 5 s on a lease of 15 s, and a holder that cannot read removes its series at once (ADR 0492); the four counts and their definitions (ADR 0493); a walk in memory and a counter with two indexes on Redis, never a scan of every call, and the layout version kept (ADR 0494); a registry of their own with no `node` label, absent on a node that does not hold the lease (ADR 0495).
- The Redis bookkeeping of the cluster counts ([§21](21-backend-redis.md)): the index of the calls in flight reconciled by the reads (ADR 0499); a holder's series hidden ten seconds after its ask (ADR 0500); the keys `calls:by_op`, `reconcile:in_flight`, `sampler`, `index:queues`, `index:member_ops` and the steps that maintain them (ADRs 0494, 0499).
- Exemplars ([§28.3](28-observability.md)): the trace id carried on the move of a sampled call and the field the Redis call hash gains (ADR 0503); the OpenMetrics exposition chosen by the scrape's `Accept`, the labels of an exemplar, the durations that carry one and the text format left as it was (ADR 0504).
- A node's health, connections and sessions in `GET /nodes` ([§29](29-control-plane.md), [§19](19-backend-abstraction.md)): the counts a renewal of the node lease publishes and the end of the lease the record answers (ADR 0505); health from the lease at the Backend time of the read, and what a draining node shows (ADR 0506).
- The gauges of what is open and the counter of refused credentials ([§28.3](28-observability.md)): a connection counts from the accept that gave it a place to the drop of its socket, a connection mid-handshake included, on each data Listener by its name and on the control port as `control` (ADR 0496); a Session counts from its `Welcome` to the end of its conversation (ADR 0497); a refused credential counts once where it is decided, by four surfaces and seven reasons chosen by exhaustive matches, never by free text (ADR 0498, ADR 0509, ADR 0510); the free credits of a group are what its registrations advertised less what claims have used since (ADR 0508); what a holder of the sampler lease shows is hidden at its deadline through the waits between its turns, and a turn the Backend does not answer is dropped (ADR 0507).
- Logs ([§28.2](28-observability.md)): the span a line belongs to and that the audit line carries the call's (ADR 0474); a payload logged once, only for an op that opts in and only at DEBUG, decoded only when written, never above 64 KiB on the wire, cut and never as bytes, and no item of a stream (ADR 0475, 0484, 0485); a Responder Session keeps the trace of an attempt only until it learns the attempt is over, and at most 1024 (ADR 0483); the HTTP edge's context from the admitted call (ADR 0476); a re-attach's lines carry the trace of the record its attach read (ADR 0488); the audit line keeps empty `trace_id` and `span_id` keys (ADR 0489); a span description the drain gave up on is counted lost once and never exported (ADR 0490); a call of no tenant carries no tenant attribute or field (ADR 0487).
- The canonical rendering of the effective config and its hash ([§7.4](07-configuration.md)): JSON with sorted keys, a secret as the reference that names it, an inline client-secret hash as a digest of it, and a URL field that is not a secret refusing credentials (ADRs 0380, 0381, 0393, 0394).
- The shapes, queries and rules of the Admin API's reads and writes beyond the table of [§29.1](29-control-plane.md): [§29.1.1](29-control-plane.md) whole (ADRs 0363 to 0392, 0397 to 0399, 0401 to 0413, 0425 to 0428, 0430).
- What `ostrel ctl` and `ostrel contract` take, print and leave with: [§29.4.1](29-control-plane.md) whole (ADRs 0414, 0415, 0422 to 0424, 0429, 0431), and how it logs in, what it caches and what it never prints ([§25.4](25-auth.md), the `GET /login` row of [§29.1.1](29-control-plane.md), ADRs 0416 to 0421, 0432 to 0441).
- A heartbeat step unanswered at the next due one is given up ([§18.3](18-responders.md), ADR 0518), its renewal and its pass asked at once and each kept or given up on its own, and `config check` warning of a heartbeat interval not above the Redis command timeout ([§7.4](07-configuration.md), ADR 0558); the bounds on a registration's queue subscription and on a party's watch of a call run on the node's clock ([§18.5](18-responders.md), ADRs 0520 and 0522).
- The bounds on one attempt of an SDK: a connect of 10 s on every channel, and 10 s on one attempt to re-attach or to open a Responder's `Session`, after which the attempt's connection is given up and the next attempt connects anew, the attempt to open a Responder's `Session` starting at 2 s and doubling with each attempt no node answered up to the 10 s ([§17.4](17-cancellation-detach-attach.md), ADRs 0539, 0540 and 0548).

## 33.2 Resolved open items

The open items of the implementation baseline were decided by the product owner; each decision is an ADR. There are no open product items; new questions are raised and settled as ADRs.

| Item | Decision |
|---|---|
| Performance targets | Adopted as non-binding targets, benchmarked from M2, also on a constrained Redis — [ADR 0028](../adr/0028-performance-targets.md), [§31](31-milestones.md) |
| Redis Cluster; multi-region | Out of scope for v1; Redis Cluster would be a separate backend kind — [ADR 0029](../adr/0029-redis-cluster-and-multi-region.md) |
| Licensing and dependency policy | Apache-2.0; permissive dependencies only, enforced by cargo-deny — [ADR 0027](../adr/0027-licensing-and-dependency-policy.md) |
| Protobuf extension numbers | Keep 50100/50101 until a public 1.0 is planned — [ADR 0030](../adr/0030-protobuf-extension-numbers.md) |
| `ALL` collect semantics | `OK` only if every branch is `OK` — [ADR 0031](../adr/0031-broadcast-collect-all-semantics.md) |
| Client registry hot reload; UI config overrides | Deferred; restart to apply — [ADR 0032](../adr/0032-restart-to-apply-configuration.md) |
| `UNAVAILABLE` retry-safe for AT_MOST_ONCE | Yes — [ADR 0033](../adr/0033-unavailable-retry-safe-for-at-most-once.md) |
| Stream caller disconnect | Immediate cancel (amends L67 for streams) — [ADR 0034](../adr/0034-stream-caller-disconnect-cancels.md), [§16.7](16-streaming.md) |
| Extra metric labels | Approved — [ADR 0035](../adr/0035-auxiliary-metric-labels.md) |
| `ATTEMPT_TIMEOUT` | Retry value for AT_LEAST_ONCE only — [ADR 0036](../adr/0036-attempt-timeout-retry.md) |
| `stop_grace` | Optional, unset by default, 5 m recommended in production — [ADR 0037](../adr/0037-stop-grace-default-unset.md) |
| Attach/cancel by creating client | Yes — [ADR 0038](../adr/0038-attach-and-cancel-by-creating-client.md) |
| Cancelled broadcast outcome | Call-level `CANCELLED` (amends L54) — [ADR 0039](../adr/0039-cancelled-broadcast-outcome.md) |
| Release artefacts | Static musl binaries by `cargo-zigbuild`; the image on distroless by digest as user 65532; a tag publishes `ghcr.io/naharoo/ostrel:<version>` and no `latest`; the binary reports the features it was built with — [ADR 0531](../adr/0531-the-binary-reports-the-features-it-was-built-with-and-the-release-check-reads-them-from-the-binary.md), [0532](../adr/0532-the-release-binaries-are-static-musl-builds-made-by-cargo-zigbuild-named-by-target.md), [0533](../adr/0533-the-image-is-distroless-static-by-digest-runs-as-65532-serves-with-no-shell-and-carries-oci-labels.md), [0534](../adr/0534-a-tag-v-version-publishes-the-image-and-the-two-binaries-nothing-publishes-latest.md), [§4.3](04-repository-crates-build.md) |
| Example manifests | `deploy/examples/` holds one file per object kind with a Secret template that is not applied; the node pod waits 5 s in `preStop` (a courtesy that spares callers a reconnect, not what keeps their calls) and has a 45 s grace period; clause 6 runs them on `kind` — [ADR 0535](../adr/0535-the-example-manifests-differ-from-the-sketch-of-the-appendix-in-what-the-node-as-built-reads-and-serves.md), [ADR 0536](../adr/0536-the-node-pod-waits-before-it-stops-because-a-node-with-nothing-to-drain-stops-before-the-service-withdraws-it.md), [ADR 0537](../adr/0537-clause-6-runs-the-examples-on-a-kind-cluster-with-a-responder-and-a-caller-outside-it-and-a-call-that-broke-before-it-was-accepted-is-repeated-and-counted.md) |
| What survives a Redis failover | A call whose every write was replicated before the primary was lost; a call whose writes were not is unknown to the promoted primary (`NOT_FOUND`) — [ADR 0550](../adr/0550-a-call-survives-a-redis-failover-when-every-write-of-it-was-replicated-before-the-primary-was-lost-and-the-failover-scenarios-read-it-after-the-nodes-reach-the-promoted-replica.md) |
