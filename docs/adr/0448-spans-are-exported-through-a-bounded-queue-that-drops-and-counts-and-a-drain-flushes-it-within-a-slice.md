# 0448. Spans are exported through a bounded queue that drops and counts, and a drain flushes it within a slice

- Status: Accepted. Amended by [0463](0463-a-drain-ends-the-control-ports-writes-then-the-span-reads-then-flushes-while-the-lease-is-given-up-and-the-audit-log-is-finished-last.md), [0464](0464-every-dropped-span-is-reported-by-the-export-task-on-its-own-interval-an-invalid-sample-ratio-refuses-the-start-and-a-caller-that-sets-the-sampled-flag-costs-the-node-a-bounded-queue.md)
- Date: 2026-12-15

## Context

A span is handed to the sink at the end of a call or an attempt, on the path that answers the caller. An exporter that
blocks, or fails the call, because a collector is slow or gone would make tracing a way to take the node down.

## Decision

The `ostrel` binary's sink converts a sampled span and offers it to a bounded queue (2048 spans) with `try_send`. A full
or closed queue drops the span and counts it; one WARN line, at most once a minute, says how many were dropped, since
§28.3 names no metric for it. One task takes batches of at most 512 spans, waits at most one second for a batch to
fill, and gives an export up after a fixed 10 seconds, whether the collector refused or never answered; the next batch
goes out regardless. The drain flushes the queue for at most five seconds, and never past the end of the shutdown,
beside the node's giving its lease up; what is still queued then is lost and said so. The batch processor of the
OpenTelemetry SDK is not used: it keeps its own thread and clock, and neither can be held open by a test.

## Consequences

An unreachable collector costs spans, never a call, and holds a drain for the slice at most. The 10 second bound and the
five second slice are fixed, not configuration: §7 spells no key for either.
