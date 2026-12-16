# 0464. Every dropped span is reported by the export task on its own interval, an invalid sample ratio refuses the start, and a caller that sets the sampled flag costs the node a bounded queue

- Status: Accepted. Amends [0448](0448-spans-are-exported-through-a-bounded-queue-that-drops-and-counts-and-a-drain-flushes-it-within-a-slice.md), [0450](0450-a-trace-the-node-starts-is-sampled-by-comparing-its-id-with-the-ratio.md)
- Date: 2026-12-15

## Context

The drop warning spoke only when a drop happened after its interval, so a burst followed by silence was reported as
one span or not at all, and the total was read by nothing but tests. A dead export task was silent, a flush called it
done, and the lost-spans warning of the drain had no count. A sample ratio outside [0, 1] fell back to sampling
nothing without a word, though the config check refuses it. A caller on a public listener can send the sampled flag
on every call, and parent-based sampling honours it.

## Decision

- The export task reports on its own timer, once every 60 s while it runs and again when a flush ends: one `WARN` line
  with `dropped` (the drops since the last line) and `total`; an interval with no drop says nothing. The timer and the
  rate limit of the "refused" and "did not answer" lines are tokio's, which the export task's own waits run on: the
  `ostrel-core` rule of one clock is about what the node decides from time, and these lines decide nothing. The
  exception is recorded here and nowhere else.
- A flush ends `Done`, `TimedOut` or `Stopped`; the last is an export task that panicked. The sink says once, as an
  `ERROR`, that the export task stopped when it finds its queue closed before any flush began; the flush says it if
  the sink has not. A queue closed by a flush is not that.
- The drain's lost-spans warning gives `lost`: the spans queued plus the batch in flight, which the sink and the
  export task count together.
- The sink reserves queue space before it converts a span, so a full queue costs the answering call no allocation.
- `observability.otlp.sample_ratio` is converted by `SampleRatio` at the start; a value it refuses refuses the start. The
  config check keeps its own refusal, since `ostrel-config` cannot see `ostrel-core`; no value that passes the check
  can reach the start's refusal.
- A caller that sets the sampled flag of its `traceparent` on every call makes the node export every span of those
  calls. This is parent-based sampling as the spec has it; the queue's bound and the drop line above are what limit
  the cost, and the listener's authentication decides who may send a `traceparent` at all.

## Consequences

An operator sees every drop, in lines that add up to the total. A node whose export task died says so once and
counts what it dropped afterwards.
