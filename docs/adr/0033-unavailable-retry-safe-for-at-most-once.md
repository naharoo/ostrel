# 0033. UNAVAILABLE is retry-safe for AT_MOST_ONCE

- Status: Accepted. Amends L36 in [0004](0004-delivery-outcomes-retries.md)
- Date: 2026-12-03

## Context

When the Backend fails during admission, the Node may or may not know whether the call was admitted. If the adapter can prove the admission never executed, retrying is safe even for AT_MOST_ONCE operations. L36 does not list this case.

## Decision

`UNAVAILABLE` — the Backend adapter proves admission never executed (`BackendError::NotExecuted`) — is in the AT_MOST_ONCE retry-safe set and is allowed in `retry_on` for both delivery modes. This extends L36.

Ambiguous Backend failures remain `INTERNAL` with detail `BACKEND_AMBIGUOUS` and are never retried.

## Consequences

- Transient Backend outages before admission can be retried transparently.
- Backend adapters must distinguish "definitely not executed" from "unknown" in their error types; misclassifying an ambiguous failure as `NotExecuted` would cause duplicate execution.
- The conformance suite needs fault-injection cases for both error kinds.
