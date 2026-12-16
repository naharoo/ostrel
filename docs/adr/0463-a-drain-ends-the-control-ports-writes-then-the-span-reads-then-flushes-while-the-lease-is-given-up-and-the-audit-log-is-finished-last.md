# 0463. A drain ends the control port's writes, then the span reads, then flushes while the lease is given up, and the audit log is finished last

- Status: Accepted. Amends [0448](0448-spans-are-exported-through-a-bounded-queue-that-drops-and-counts-and-a-drain-flushes-it-within-a-slice.md). Amended by [0478](0478-the-drain-waits-for-span-reads-for-half-its-slice-and-exports-with-the-rest.md)
- Date: 2026-12-15

## Context

A call a control-port write ends (an operator's cancel) queues its spans only when the write ends; the read that
describes an ended call runs detached from the answer (ADR 0456). A flush that starts before either has finished loses
those spans, and counts them dropped.

## Decision

The drain's order is: the connections close or are cut; the housekeeping stops; the writes of the control port end,
waited for at most half of the time left before the end of the shutdown (`a write ... was still running` is logged
when that runs out); the detached span reads end, waited for inside the flush's own slice; the queue is flushed
while the lease is given up, both bounded by the end of the shutdown, so that the flush never delays the leave; the
ops port stops; the audit log appends what it holds until the end of the shutdown. The audit log is finished after
the lease is given up, as it was: it needs no lease, and its time is the end of the shutdown whatever a stuck write
took.

## Consequences

A cancel in flight when a node drains is exported with its call. A write the Backend never answers costs the node half
of the time it has left, then the flush and the audit log share the rest. `finish_writes` is split into `writes_ended`
and `finish_audit`.
