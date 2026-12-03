# 0036. Attempt timeout and retry

- Status: Accepted. Amends L35/L36 in [0004](0004-delivery-outcomes-retries.md)
- Date: 2026-12-03

## Context

L35 introduces an optional `attempt_timeout_ms` but does not say which outcome a timed-out attempt produces or whether it can be retried. A timed-out handler may have executed, so retry safety depends on the delivery mode.

## Decision

`attempt_timeout` produces an attempt-level `DEADLINE_EXCEEDED` with `detail_code` `ATTEMPT_TIMEOUT`. `RetryOn` gains `ATTEMPT_TIMEOUT`, allowed only for `AT_LEAST_ONCE`, consistent with L36: the handler may have run.

## Consequences

- Callers and dashboards can tell an attempt timeout from the overall call deadline by `detail_code`.
- The Registry rejects `ATTEMPT_TIMEOUT` in `retry_on` for AT_MOST_ONCE operations.
- A timed-out attempt is cancelled like any deadline, so its dedup handling follows L32.
