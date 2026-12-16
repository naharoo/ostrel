# 0504. Exemplars are served only in the OpenMetrics exposition, chosen by the scrape's Accept, and the text format is never changed

- Status: Accepted
- Date: 2026-12-15

## Context

`observability.metrics.exemplars` was documented and warned about at start-up as unbuilt. The locked `prometheus-client` 0.26.0 has `HistogramWithExemplars`, whose exemplars its text encoder (`prometheus_text`) drops and its OpenMetrics encoder (`text`) writes. The node renders two registries (the node's and the cluster gauges), each of which ends its own OpenMetrics document with `# EOF`.

## Decision

- With the key on, the duration of a call that finished (`ostrel_call_duration_seconds`) carries the trace id of a sampled call as the exemplar label `trace_id`, and nothing else is an exemplar label (no `span_id`: an observation holds no span). A call whose move carries no trace id attaches none; with the key off none is attached and the histograms behave as before. `ostrel_admission_duration_seconds` and `ostrel_backend_requests_seconds` attach none: a Backend request belongs to no call, and an admission's own trace is not known to the metric at that point without a read of the span state; they stay plain histograms.
- A scrape of `/metrics` gets the OpenMetrics document (`application/openmetrics-text; version=1.0.0; charset=utf-8`) when the key is on and its `Accept` ranks `application/openmetrics-text` strictly above every range asking for the text format (`text/plain`, `text/*`, `*/*`) by `q`; a range with an unreadable media type or a `q` that is not a number from 0 to 1 is ignored; a tie, no header, no OpenMetrics range or `q=0` get the text format, as today, byte for byte. With the key off every scrape gets the text format. A scrape is never refused for its `Accept`.
- The OpenMetrics document is both registries encoded without their own end markers and one `# EOF`. The startup warning that none are attached is removed.

## Consequences

A scraper that does not ask for OpenMetrics sees no change. Prometheus, which offers both types with `q` values, gets the OpenMetrics document once an operator turns the key on and starts to ask for it. The exemplar of a bucket is the last one observed in it, which is what the library keeps.
