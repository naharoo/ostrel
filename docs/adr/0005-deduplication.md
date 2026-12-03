# 0005. Deduplication

- Status: Accepted
- Date: 2026-12-03

## Context

Callers retry, networks duplicate and AT_LEAST_ONCE redelivers; without Ostrel-side idempotency the same business request could run several times. This decision defines when Ostrel recognises a duplicate, how it is scoped, how long it is remembered and what a late duplicate receives. These items come from the former ledger section "Dedup (Ostrel-side idempotency)".

## Decision

- **L38.** Ostrel won't call responders again for a known idempotency key (op marked idempotent, key present) within a configurable window; all configurable.
- **L39.** Key scope `(op, tenant or principal, key)`; scope claim chosen in IDL.
- **L40.** Duplicate while original running → attaches to the same in-flight call.
- **L41.** Same key different payload → `IDEMPOTENCY_CONFLICT`; store request hash.
- **L42.** `idempotency_window` global default + per-op override; registration rejects window shorter than op timeout.
- **L43.** `max_cached_result_bytes` (global + per op); too large → key still dedups but late duplicate gets `RESULT_EXPIRED`.
- **L44.** Dedup is request-response only (streams can't replay).
- **L45.** Dedup storage in the backend (atomic SET-NX-like claim mapping key → call_id in Redis).
- **L46.** Caveat accepted: dedup does not remove need for idempotent handlers under ALO redelivery.

## Consequences

- Admission must perform the dedup claim atomically together with the call record, so the Backend `admit` operation carries it (see L81 in [0009](0009-clustering-and-backend.md)).
- Storing a request hash per record makes payload mismatches detectable without storing the request itself.
- Results above `max_cached_result_bytes` are not cached, so late duplicates cannot get them back; callers must handle `RESULT_EXPIRED`.
- Streaming operations get no Ostrel-side idempotency at all.
- Handler authors cannot rely on dedup alone for AT_LEAST_ONCE operations.
