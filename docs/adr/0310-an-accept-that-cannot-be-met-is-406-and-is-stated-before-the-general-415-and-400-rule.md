# 0310. An `Accept` that cannot be met is 406, and that exception is stated before the general 415 and 400 rule

- Status: Accepted. Amends [0296](0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md)
- Date: 2026-12-13

## Context

[ADR 0296](0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md) decides that an `Accept` the edge cannot meet is `406` with the detail code `ACCEPT_UNSUPPORTED`, and that `REJECTED/UNSUPPORTED` is `415` or `400` by detail code. As accepted, its decision 2 says that *any other* detail code is `400`, and `ACCEPT_UNSUPPORTED` is such a code, while its decision 3 says `406`: one input has two statuses. Its decision 1 also leaves `ACCEPT_UNSUPPORTED` out of the detail codes `ostrel_proto::detail_code` gains.

This ADR amends [ADR 0296](0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md).

## Decision

1. `ostrel_proto::detail_code` gains `CONTENT_TYPE_UNSUPPORTED`, `PATTERN_UNSUPPORTED` and `ACCEPT_UNSUPPORTED`. `Rejection::ListenerUnsupported` carries `PATTERN_UNSUPPORTED`, on both edges.
2. **The exception first.** `REJECTED/UNSUPPORTED` with `ACCEPT_UNSUPPORTED` is **406**: an `Accept` the edge cannot meet, and a `REQUEST_STREAM` op called without `Accept: text/event-stream`, since its result can only be streamed. It is a row of its own in the table.
3. Of the other detail codes under `REJECTED/UNSUPPORTED`, `CONTENT_TYPE_UNSUPPORTED` is **415**, and any other, `PATTERN_UNSUPPORTED` included, is **400**.
4. Decisions 4 and 5 of ADR 0296 stand as accepted.

## Consequences

The status of every `REJECTED/UNSUPPORTED` follows from one reading order: `ACCEPT_UNSUPPORTED`, then `CONTENT_TYPE_UNSUPPORTED`, then the rest. The decisions of ADR 0296 are otherwise unchanged; where its decisions 1 to 3 differ from these, these decide.
