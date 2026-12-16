# 0503. A move names the trace id of a sampled call, so an exemplar needs no Backend read

- Status: Accepted
- Date: 2026-12-15

## Context

The duration of a call is observed on the node that read the answer of the transition that finished it, which may not be the node that admitted the call. The answer is a `CallMove`, which says whether the call's trace is sampled and nothing of the trace. An exemplar links a slow bucket to the trace that explains it, so it needs the trace id at the moment of the observation. Two designs were open: the node reads the call's record once per sampled end (one Backend read per sampled call), or the move carries the id.

## Decision

`CallMove` gains `trace_id: Option<String>`: the 32 hex digits of the trace id of the traceparent the call was admitted with, present exactly when `sampled` is true. `sampled` keeps its meaning and its tests; `is_sampled` is now `sampled_trace_id(..).is_some()`, so both are read by one function and cannot disagree. Every transition answers it, replays included (conformance F404).

The memory adapter derives it from the stored record. Redis writes it at admission into a new field `trace_id` of the call hash (the `admit` script takes one more argument after the sampled flag, empty for an unsampled call) and every script that builds a move row appends it after `sampled`. Both are additions: a call admitted before has no field and reads as none, and the scripts and the node that reads their rows ship together, as for every added field. The layout version stays: no existing key or field changes its meaning, and the product has no deployed node to read a row of another shape.

No extra Backend read is made: the second design is not built.

## Consequences

A node that observes the end of a call it did not admit still has the trace id. A call whose trace context cannot be read has none and gets no exemplar. The Redis call hash is one field larger for every call, an empty one for an unsampled call.
