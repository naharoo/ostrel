# 0299. `STREAM_INTERRUPTED` reaches an HTTP caller only as an SSE `final` event, and `SDK_UNSUPPORTED` and `INCOMPATIBLE_CONTRACT` are 502

- Status: Accepted
- Date: 2026-12-13

## Context

The table of [§24.7](../spec/24-edge-http.md) has no row for `STREAM_INTERRUPTED`, `REJECTED/SDK_UNSUPPORTED` or `REJECTED/INCOMPATIBLE_CONTRACT`, while the acceptance of M5 says every outcome maps to a status. A stream is not readable through `/v1/calls`, and a request-stream's result is an SSE body already begun, so its status line was sent before the outcome was known.

## Decision

1. `STREAM_INTERRUPTED` has **no HTTP status**: it reaches an HTTP caller only as the `outcome` of an SSE `final` event, and the table says so.
2. `REJECTED/SDK_UNSUPPORTED` and `REJECTED/INCOMPATIBLE_CONTRACT` are **502**. A request over HTTP names no SDK and no registration, so a call made over HTTP does not produce either; the rows exist so the mapping is total.
3. The rows for `REJECTED/UNSUPPORTED` and for an `Accept` that cannot be met follow [ADR 0296](0296-an-unsupported-content-type-is-415-and-an-unsupported-pattern-400-by-detail-code.md).

## Consequences

The mapping is total: every outcome code and reject reason has a row, or a stated reason for none.
