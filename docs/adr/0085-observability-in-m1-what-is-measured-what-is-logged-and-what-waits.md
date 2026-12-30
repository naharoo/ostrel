# 0085. Observability in M1: what is measured, what is logged, and what waits

- Status: Accepted. Amended by [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md), [0190](0190-span-ids-are-stored-on-the-call-and-on-each-attempt-the-node-draws-them-and-the-backend-keeps-the-first.md)
- Date: 2026-12-05

## Context

[§28](../spec/28-observability.md) specifies tracing, logs and metrics for a node that retries, deduplicates,
streams, throttles and exports spans. M1 is a node whose calls are `AT_MOST_ONCE` unicast request-response
with no retries, no dedup, no quotas and no streams ([M1 scope](https://github.com/naharoo/ostrel/blob/07f281b12/docs/milestones/M1.md)), so most of the table of
[§28.3](../spec/28-observability.md) has nothing to measure yet, and two facts of the code shaped what can be
measured at all:

- **A transition does not say what it made of a call.** `resolve`, `complete` and `cancel` answer `Applied`,
  `Accepted` or `Finished`, never the call's outcome, op, group or age, and a reaper handler that ended a call
  learns none of them. The only place that knows is the call's record, read after the transition.
- **The call record carries one trace context**, the caller's, and the attempt record carries no span id.
  `Invocation.trace` is the record's trace unchanged.

## Decision

### Metrics: what ships, and what each number means

Ten metrics ship, each with the name, type and label set of the table of
[§28.3](../spec/28-observability.md). The labels beyond that table's core set are those of
[ADR 0035](0035-auxiliary-metric-labels.md). A test reads the exposition back and compares every metric, shipped
or not, to a copy of the table, so a shipped metric cannot drift and an unshipped one cannot be half there.

| Metric | Type | Labels | M1 |
|---|---|---|---|
| `ostrel_calls_total` | counter | op, exchange_pattern, outcome, node | **shipped** |
| `ostrel_call_duration_seconds` | histogram | op, outcome, node | **shipped** |
| `ostrel_admission_duration_seconds` | histogram | op, node | **shipped** |
| `ostrel_attempts_total` | counter | op, group, outcome, node | **shipped** |
| `ostrel_deprecated_calls_total` | counter | op, node | **shipped** |
| `ostrel_backend_requests_seconds` | histogram | method, node | **shipped** |
| `ostrel_backend_errors_total` | counter | method, kind, node | **shipped** |
| `ostrel_reaper_claims_total` | counter | kind, node | **shipped** |
| `ostrel_registry_invalid_ops` | gauge | node | **shipped** |
| `ostrel_build_info` | gauge | version, protocol, node | **shipped** |
| `ostrel_redeliveries_total`, `ostrel_retries_total` | counter | | deferred: the core loop makes one attempt and no redelivery |
| `ostrel_stream_items_total` | counter | | deferred: no streams |
| `ostrel_dedup_total`, `ostrel_throttled_total` | counter | | deferred: no dedup records and no quotas |
| `ostrel_kms_requests_total` | counter | | deferred: no KMS key provider |
| `ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations`, `ostrel_responder_free_credits` | gauge | | deferred: sampled from the Backend by one node at a time, which needs a sampling loop and Backend counts that no port method gives cheaply; the next observability work package |
| `ostrel_connections`, `ostrel_sessions` | gauge | | deferred: each needs a hook in the edge's connection and Session lifetime, which is edge work with no M1 acceptance behind it |
| `ostrel_auth_failures_total` | counter | | deferred: each of the surfaces (data, control, token endpoint) would need a hook in its own failure path |

What the shipped metrics count, and where they are approximate:

- **A call or an attempt is counted when a node's own transition ended it**, from the call's record read once
  after the transition applied (`measure_end` in `ostrel-core` reads it; `MeteredBackend` in `ostrel` asks).
  One wrapper over the Backend port sees every end, so no handler constructor changes and no handler can forget
  to count. The cost is one extra Backend read per ended attempt or call, timed and counted like any other
  (`method="call"`).
- **A measurement never fails what it measures.** A record that cannot be read, a clock that cannot date the
  finish, a record no node of this release wrote, are each logged at `WARN` and skipped, and the part that can
  be measured still is.
- **Rejected calls are not counted.** A call the admission pipeline refuses never reaches the Backend, and the
  step that refused it does not always know the op, so `ostrel_calls_total` has no `REJECTED` series yet and
  `ostrel_admission_duration_seconds` times admitted calls only.
- **The counters are approximate, in both directions.** A node that dies between a transition and its read
  counts nothing (an under-count). The port answers an exact replay of a result with the original completion,
  `Accepted`, so **a replayed result is counted again: a responder that redelivers a result after a
  `ResultAck{retry}` inflates `ostrel_attempts_total` and the call counters (an over-count)**. This is a known
  limitation, not desired behaviour. It is kept because telling a replay from a first completion needs a change
  to the Backend port, which this work package does not make. The test that pins it is named
  `known_limitation_a_replayed_result_is_counted_again_…`, so a port that says a completion was a replay makes
  it fail on purpose. Neither effect is a fault of the call itself.
- **`node` is a constant label of the registry**, so no recording method takes it and none can leave it out.
  `observability.metrics.group_label: false` leaves `group` out of `ostrel_attempts_total`'s series.
  `observability.metrics.exemplars` is not supported: a node that is configured with it says so in its log.
- **`ostrel_registry_invalid_ops` is sampled at the scrape** from the latest revisions the node holds, so it is
  never stale and no loop updates it.
- The exposition is the Prometheus text format, whose counters get the `_total` suffix.
  `prometheus-client` registers each counter under the name without it.

### Logs

- A JSON line carries `ts`, `level`, `target`, `msg`, the node's `node_id` once the node is named, the fields of
  its event, and, **inside a `call` span, the call context**: `trace_id`, `call_id`, `op`, `group`, `attempt`,
  `client_id`, `tenant` and `outcome`. The one home of those names and of the span's name is
  `ostrel_core::call_log`, and a test fails if the span declares any other.
- A node works on a call inside that span at the places that log about one: the stream of a party waiting on a
  call, the Session that hears a responder's result, and the reapers that handle a due entry of a call or an
  attempt. Only the fields of a span of that name reach a line, so no other span can put one there.
- `tenant` is dropped where `observability.logs.include_tenant` is false.
- **Payloads and tokens are never logged.** No field of a call span can carry one, and a field of an event named
  `payload`, `token`, `authorization`, `secret`, `password` or one of their obvious variants is written as
  `[redacted]` whatever it holds, so a careless `tracing::info!(payload = …)` leaks nothing and shows that it
  tried. A test carries a payload and a bearer token through an `Invoke` and finds neither in what the node
  logged at every level. This is a safety net, not a filter of arbitrary text: a message that interpolates a
  payload into its text is a bug of the call site.
- The logger is installed before the config is read and before the node has a name, so a node tells it both
  after the fact (`telemetry::announce_node`), through the dispatcher and not through a global.
- **Deferred:** `span_id` (see the span question below), user attributes in `log_user_attributes` (no call in
  M1 carries any: user tokens are refused as unsupported), and `log_payloads` with DEBUG payload logging, which
  is outside M1. The text format, meant for a developer, prints the call span in its own notation rather than
  flattening it.

### Tracing

- **Propagation holds as built:** the caller's `traceparent`, `tracestate` and `baggage` travel from the call
  header into the call record and out to the responder in `Invocation.trace`, unchanged, each leg under a
  test of its own.
- **Spans, OTLP export and `span_id` in logs are deferred out of M1, and nothing changes in the Backend port or
  the call record for them.** [§31](../spec/31-milestones.md) scopes M1 as probes, logs, basic metrics and
  tracing *propagation*, and puts the full metrics set in M5, so emitting spans was never M1 scope. OTLP export
  would add the OpenTelemetry crates with nothing to export, because the spans of
  [§28.1](../spec/28-observability.md) need the question below settled first.
- `observability.otlp` configures an endpoint nothing reads, so a node that is configured with one, or with
  `observability.metrics.exemplars`, says in its log that this release does nothing with it.

### Dependencies

One new crate: `prometheus-client` 0.26.0 (Apache-2.0 OR MIT), with its derive crate and `dtoa`. It keeps typed
label sets, the histogram and the text encoding, which are most of a metrics library, without a global
recorder or an HTTP server. `tracing-subscriber`'s `json` feature is no longer used and is dropped.

## Open for whichever work package builds spans

[§28.1](../spec/28-observability.md) has Ostrel's call and attempt spans emitted at their end by whichever node
ends them, "with span ids pre-allocated at admission/dispatch and stored in the call record", and the attempt
span's context sent to the responder. The call record has no field for a span id and neither has the attempt
record, so carrying them is a change to the Backend port or to the stored call record. Two options, with what
each costs:

1. **Store them.** Add `call_span_id` to `CallRecordInit` (a new locked field of `internal/v1/records.proto`) and
   a span id to `AttemptRecord` (the port type, both adapters and the conformance suite). Faithful to the spec;
   touches `ostrel-backend`, both adapters and the proto, and records written before the change lack ids.
2. **Derive them.** Make each id a hash of `call_id`, and of `call_id` with the attempt number for an attempt
   span, so any node reproduces the ids without a stored field. No port or record change; the ids are
   deterministic rather than stored, which departs from the letter of the spec and adds a hash dependency to
   `ostrel-core`.

Until a work package chooses, logs carry no `span_id` and `Invocation.trace` is the caller's own context.
The question is tracked in [DEFERRED](../DEFERRED.md).

## Consequences

- An operator gets the call, attempt, admission, Backend and reaper numbers of a node, and a log line that
  says which call it is about, without any handler having been taught to count.
- Every Backend method call goes through one more wrapper, and every ended attempt or call costs one more read.
- The counters are approximate under node death and replays, and have no `REJECTED` series, until the Backend
  says what a transition made and the pipeline says what it refused.
- A deferred metric is added by registering it in `Metrics` and moving its row in the test's copy of the table.

## Alternatives considered

- **A global recorder** (`metrics` and its exporter): rejected, because code that records into a process-wide
  recorder is code no test can read back in isolation, and the exporter brings its own HTTP server.
- **Counting inside each handler**: rejected, because a handler's `Applied` carries no outcome, op or group, and
  each of the six would need the node's metrics through its constructor.
- **Hand-writing the exposition**: rejected, because histograms with labels, escaping and the type lines are
  well past forty lines and are what a scraper depends on being exact.
