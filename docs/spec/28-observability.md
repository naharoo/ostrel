# 28. Observability

## 28.1 Tracing (OpenTelemetry, W3C Trace Context)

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
- A call that has no tenant carries no `ostrel.tenant` attribute and no `tenant` log field, whatever `logs.include_tenant` says [SD] ([ADR 0487](../adr/0487-a-call-of-no-tenant-carries-no-tenant-attribute-on-its-spans-and-no-tenant-field-on-its-lines.md)).
- Sampling: parent-based; root spans sampled at `otlp.sample_ratio`. Export via OTLP (gRPC or HTTP).
- A trace a node starts is sampled when the first four bytes of the low half of its id, read as a fraction of 2^32, are below the ratio, and the answer travels in the trace flags stored with the call [SD] ([ADR 0450](../adr/0450-a-trace-the-node-starts-is-sampled-by-comparing-its-id-with-the-ratio.md)). A node with no `otlp` has no exporter, samples nothing it starts and reads no record to describe an ended call [SD] ([ADR 0451](../adr/0451-a-node-with-no-otlp-endpoint-has-no-exporter-and-reads-no-record-to-describe-an-ended-call.md)).
- Spans reach the exporter through a bounded queue that drops and counts what does not fit; an export is given up after 10 seconds and a drain flushes for at most 5 seconds [SD] ([ADR 0448](../adr/0448-spans-are-exported-through-a-bounded-queue-that-drops-and-counts-and-a-drain-flushes-it-within-a-slice.md)). `otlp.headers` is `name=value` pairs separated by commas [SD] ([ADR 0452](../adr/0452-the-headers-of-the-collector-are-a-secret-of-name-value-pairs.md)). An HTTP endpoint is a base URL and `/v1/traces` is appended [SD] ([ADR 0449](../adr/0449-the-otlp-exporter-is-built-in-the-binary-and-its-http-transport-rides-the-workspace-reqwest.md)). How events, links and status are written, and which parents are marked remote [SD] ([ADR 0453](../adr/0453-span-events-links-and-status-are-converted-as-the-opentelemetry-data-model-does.md), [ADR 0465](../adr/0465-the-parent-of-an-admission-span-is-exported-as-remote-and-the-parent-of-a-call-span-as-local.md)).
- The caller SDK sends the current context under an `ostrel.call` span and the Responder SDK runs a handler under an `ostrel.handle` span [SD] ([ADR 0454](../adr/0454-the-sdk-sends-the-current-context-under-an-ostrel-call-span-and-runs-a-handler-under-an-ostrel-handle-span.md)).

## 28.2 Logs

- Structured JSON lines to stdout (`--log-format text` for dev).
- Standard fields: `ts`, `level`, `target`, `msg`, `node_id`, and when in call context: `trace_id`, `span_id`, `call_id`, `op`, `group`, `attempt`, `client_id`, `tenant` (if `logs.include_tenant`), `outcome`; `lost_node_id` on the one line that says the cluster gave up the lease of a node that stopped heartbeating (the `node_id` of that line is the node that logs it); user attributes only those in `log_user_attributes`, each as `user.<name>` and only where the call's user has it, on the lines of a call's own Invoke stream (a re-attach acts for the client alone and has no user). A name in `log_user_attributes` that ends in a never-logged word (`payload`, `token`, `secret`, `password`, `authorization`, `bearer`, `credentials`, `api_key`, `private_key`) is a structural violation, and a value is cut to 64 characters, a list to 16 entries [SD] ([ADR 0277](../adr/0277-a-logged-user-attribute-is-refused-at-startup-if-its-name-is-never-logged-and-is-cut-on-every-line.md)).
- Payloads are never logged, except when the op sets `log_payloads: true` **and** the log level is DEBUG: then request/response payloads are logged as JSON, truncated to 4 KiB [SD], after decryption. Tokens are never logged.

- A line of a call carries the span it belongs to: the span of the attempt where the line is of an attempt, else the call's span, and neither where the call has no usable trace; the audit line of a call carries the call's span [SD] ([ADR 0474](../adr/0474-a-line-of-a-call-carries-the-span-it-belongs-to-decided-in-one-place.md)). The HTTP edge's lines of an invoke carry the same context as the gRPC edge's [SD] ([ADR 0476](../adr/0476-the-http-edge-builds-the-context-of-its-lines-from-the-admitted-call.md)).
- A payload is written on one DEBUG line, once, where the node knows it: the request at admission, the response and a declared error's payload where the result of an attempt is recorded; a payload that does not decode, or is larger than 64 KiB on the wire, is written as its size, a cut text says how large the payload was on the wire, and the items of a stream are not written, the first item of a client-streaming or Channel call included [SD] ([ADR 0475](../adr/0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md), [ADR 0484](../adr/0484-the-first-item-of-a-stream-is-no-request-payload-and-admission-writes-no-line-for-it.md), [ADR 0485](../adr/0485-a-payload-above-64-kib-on-the-wire-is-not-decoded-for-a-line-and-rendering-stops-at-the-cut.md)).

## 28.3 Metrics (Prometheus/OpenMetrics on the ops port)

Call metrics use **only** the labels `op`, `group`, `exchange_pattern`, `outcome`, `node` (subset as listed). A few auxiliary metrics additionally use small, fixed technical enums (`direction`, `result`, `quota` name from config/contracts) and infrastructure metrics use bounded technical labels (`listener`, `kind`, `method`, `surface`, `reason`) — these extend the label set named in L130 and are approved in [ADR 0035](../adr/0035-auxiliary-metric-labels.md). No metric ever carries `trace_id`, `span_id`, `call_id`, client ids, user attributes or tenants. Exemplars (trace ids attached to histogram samples) are optional and off by default (`observability.metrics.exemplars`).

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
| `ostrel_reaper_passes_total` | counter | kind, node (a pass that handled, or failed and left, every entry it claimed, [ADR 0118](../adr/0118-the-passes-a-nodes-reapers-and-sweepers-make-are-counted.md)) |
| `ostrel_sweeper_passes_total` | counter | kind, node (a sweep the Backend answered, [ADR 0118](../adr/0118-the-passes-a-nodes-reapers-and-sweepers-make-are-counted.md)) |
| `ostrel_registry_invalid_ops` | gauge | node |
| `ostrel_kms_requests_total` | counter | operation, outcome, node |
| `ostrel_build_info` | gauge | version, protocol, node |

The four gauges `ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations` and `ostrel_responder_free_credits` are facts of the cluster and carry no `node` label [SD]: the node that holds the sampler lease reads them from the Backend every 5 seconds and exposes them, every other node exposes none of the four (absent, not zero), a holder that cannot read removes them at once, and an op or group that is no longer in the counts is no longer exposed [SD] ([ADR 0492](../adr/0492-a-node-samples-every-five-seconds-on-a-lease-of-fifteen-and-a-holder-that-cannot-read-removes-its-series.md), [ADR 0495](../adr/0495-the-four-sampled-gauges-live-in-a-registry-of-their-own-with-no-node-label-and-a-node-that-does-not-hold-the-lease-exposes-none-of-them.md)). The unassigned queue is the group `*` of `ostrel_queue_depth`; where `observability.metrics.group_label` is false the three gauges with `group` sum the groups of an op.

`ostrel_kms_requests_total` counts every request a node sends to the key service, a retried need once per attempt, by `operation` (`generate_data_key`, `decrypt`) and `outcome` (`ok`, `throttled`, `unavailable`, `refused`) [SD] ([ADR 0576](../adr/0576-the-aws-kms-provider-sends-each-request-once-tells-a-refusal-from-an-outage-by-the-error-and-counts-each-request-by-operation-and-outcome.md)). `ostrel_connections` counts, per `listener` (the Listener's name in the config, and `control` for the control port; the ops port has none), the connections that hold a place of their port, from their accept until their socket is dropped by whatever ends it, a connection whose TLS handshake has not finished included and a connection refused for want of a place never [SD] ([ADR 0496](../adr/0496-a-connection-counts-from-the-accept-that-gave-it-a-place-until-its-socket-is-dropped-by-a-guard-on-each-data-listener-and-the-control-port.md)). `ostrel_sessions` counts the Responder Sessions this node serves, from their `Welcome` until their conversation ends [SD] ([ADR 0497](../adr/0497-a-responder-session-counts-from-the-welcome-it-is-opened-with-until-its-conversation-ends-and-a-session-that-was-refused-is-never-counted.md)). `ostrel_auth_failures_total` counts a refused credential once, where it is decided, by `surface` (`grpc`, `http`, `token`, `control`) and a closed `reason` (`missing`, `malformed`, `expired`, `invalid`, `unknown_issuer`, `not_accepted`, `keys_unavailable`, `assertion_cache_full`), and counts no refusal of authorization, no refused token request that concerns no credential and no success [SD] ([ADR 0498](../adr/0498-a-refused-credential-is-counted-once-where-it-is-decided-under-a-surface-and-a-reason-from-closed-sets.md), [ADR 0509](../adr/0509-a-user-token-the-admission-refuses-is-counted-where-the-admission-decides-it-and-a-request-is-counted-once-because-it-ends-at-its-first-refusal.md), [ADR 0510](../adr/0510-an-issuer-whose-keys-cannot-be-had-is-the-reason-keys-unavailable-and-the-reasons-of-a-client-assertion-are-matched-exhaustively.md), [ADR 0587](../adr/0587-an-assertion-refused-for-a-full-replay-cache-is-counted-under-the-reason-assertion-cache-full.md)). `ostrel_responder_free_credits` is what the live registrations of the op in the group could claim now: what each last advertised less the invocations claimed for it since [SD] ([ADR 0508](../adr/0508-the-free-credits-of-a-group-are-what-its-registrations-advertised-less-what-claims-have-used-since.md)).

A call's duration (`ostrel_call_duration_seconds`) ends when the node read the answer of the transition that finished it, in Backend time [SD]. A call the admission refused is counted in `ostrel_calls_total` under the outcome its caller gets and observed in `ostrel_admission_duration_seconds`, once per request, and has no call duration; only an op a contract registers labels such a refusal, so a request naming any other op is counted under none, and an admission the Backend did not confirm is timed and not counted, as its call may exist and is counted when it ends [SD].

`ostrel_dedup_total` counts a call that claims an idempotency key by what the Backend answered, once per request: `new` where it created the Dedup Record, `attached` for a duplicate of a call that has not finished, `cached` for a duplicate whose kept result is returned, `expired` for a duplicate whose kept result is gone, `conflict` for a key held for another request; a call that claims no key, and one whose admission was refused before the Backend answered, is counted by none [SD].

`ostrel_throttled_total` counts each admission try that a quota refused, under the name of that quota, including a try the op's retry rule then sends again, so it can exceed the calls that end `THROTTLED`, and does not count a try whose answer was lost [SD].

`ostrel_retries_total` counts each retry the Backend scheduled, under the outcome code of the attempt that is retried: its own outcome when it ended, the outcome of the failure the core decided for an attempt no responder claimed, and the outcome of its timer for an attempt stopped for the retry [SD]. `ostrel_redeliveries_total` counts each redelivery under the op and the group the redelivered attempt was claimed in [SD]. Both are counted from the answer of the transition that made them, never from a replay ([ADR 0174](../adr/0174-a-move-names-what-the-end-of-an-attempt-led-to-so-that-retries-and-redeliveries-are-counted-from-the-answer-of-a-transition.md)).

`op` and `group` are bounded by registered contracts/groups; operators with very many groups can disable the `group` label via config `observability.metrics.group_label: false` [SD].

With `observability.metrics.exemplars` on, the duration of a call whose trace is sampled (`ostrel_call_duration_seconds`) carries its trace id as the exemplar label `trace_id`; no other label is an exemplar label, and an unsampled call attaches none [SD]. Exemplars are served only in the OpenMetrics exposition (`application/openmetrics-text`), which a scrape gets when its `Accept` ranks it above the text format and which holds both registries of the node under one `# EOF`; any other scrape gets the Prometheus text format without exemplars [SD] ([ADR 0503](../adr/0503-a-move-names-the-trace-id-of-a-sampled-call-so-an-exemplar-needs-no-backend-read.md), [ADR 0504](../adr/0504-exemplars-are-served-only-in-the-openmetrics-exposition-chosen-by-the-scrapes-accept-and-the-text-format-is-never-changed.md)).

## 28.4 Audit log

- Events: `contract.pushed`, `contract.pushed_forced`, `contract.deleted`, `contract.ownership_denied`, `call.cancelled` (any surface; with actor, reason), `call.bulk_cancelled` (filter, count), `registration.force_removed`, `payload.viewed`, `control.login`, `control.denied` (role check failures), `node.started` (version, config hash), `crypto.dek_created` (dek_id, scope; no key material).
- Record: `{id, ts, actor: {surface, subject, client_id, ip}, action, target, details, outcome, trace_id}`.
- Sinks: a log line with `target = "ostrel::audit"` (always) and the backend (`append_audit`, if `audit.store_in_backend`) with `audit.retention`. One audit log writes both from one record ([ADR 0357](../adr/0357-one-audit-log-writes-the-record-of-the-spec-to-the-log-and-the-backend.md)): the log line is written first, inline, its values are plain text with control characters escaped, `id` is a UUID version 7, and `ts` is Unix microseconds (the proto field is `at_unix_us`) [SD]. The Backend append never delays the request: it goes through a bounded queue the node's drain awaits, and a record that cannot be stored (the Backend refused it, the queue was full, the node was stopping or Backend time could not be read) is reported on the log with the event id and action, and refuses nothing [SD] ([ADR 0373](../adr/0373-recording-an-audit-entry-never-waits-for-the-backend-and-what-cannot-be-stored-is-reported-with-its-id-and-action.md)). `node.started` carries the version and `config_hash`, the SHA-256 of the canonical rendering of the effective config [SD] ([§7.4](07-configuration.md), [ADR 0380](../adr/0380-the-config-hash-is-the-sha-256-of-the-canonical-rendering-of-the-effective-config.md)); an `Authorization` header that carries no bearer token is audited as `control.denied` [SD] ([ADR 0360](../adr/0360-an-authorization-header-that-carries-no-bearer-token-is-audited-as-a-control-denial.md)). A `control.denied` of a request nobody verified is stored in the Backend at most once per peer address per interval, and logged every time [SD] ([ADR 0374](../adr/0374-a-control-denial-of-a-request-nobody-verified-is-stored-once-per-peer-address-per-interval.md)).

## 28.5 Health

[§6.3](06-deployment-runtime.md).
