# 0331. An event stream keeps alive on its own announced wait and reports a dropped body without deciding what it means

- Status: Accepted. Amended by [0336](0336-an-event-stream-is-told-to-reconnect-on-a-drain-whatever-it-follows-and-an-op-that-streams-is-refused-without-a-guard-that-no-admission-reaches.md)
- Date: 2026-12-14

## Context

A keepalive that no test can order on a condition is a flaky test waiting to happen, and a disconnect over HTTP/1.1 is noticed late. A dropped body is a client that left, but a drain drops bodies too.

## Decision

The `: ka` comment is sent every `http.sse_keepalive_interval` on `HttpWaits::keepalive`, announced as `http-keepalive:<call id>`. The writer is a bounded channel of one chunk into the body: a write waits for the connection, so a slow reader slows what is written. It reports `Sent::BodyDropped` and resolves `closed()`; the conversation ends when the party is gone and **cancels nothing** for a request-response call. Cancelling a request-stream whose caller left, and telling that from a drain, are decided where the drain is visible.

## Consequences

- The seam for the drain exists, and the drain signal of the node is handed to the edge; telling a dropped body from a drain is stage 3.
