# 0444. A call whose caller named no usable trace starts one at admission, with the admission as its root

- Status: Accepted
- Date: 2026-12-15

## Context

An `ostrel.admit` span with no caller span is a root, and a call span needs a parent that exists and a trace id that
every node reads from the record. A call stored with no trace context could never have its spans described by the
node that ends it.

## Decision

When a node describes spans and the caller's `traceparent` is absent or unusable, the admission draws a trace id and
its own span id, and the call is stored with the `traceparent` that names that trace and the admission span as the
parent, flags `00`, no `tracestate`, and the caller's `baggage` unchanged. The admission span is then the root and the
call span its child, where the table of spans names the caller's span. A usable `traceparent` is stored exactly as it
came. A node that describes no spans stores what it always did.

## Consequences

A caller that sends no context still gets one trace per call. Sampling is the exporter's: a minted trace is not
sampled by flag, and the exporter decides by its ratio.
