# 0006. Broadcast

- Status: Accepted. Amended by [0039](0039-cancelled-broadcast-outcome.md) (L54); L52/L54 `ALL` semantics clarified by [0031](0031-broadcast-collect-all-semantics.md)
- Date: 2026-12-03

## Context

Some operations must reach every Group that serves them rather than one Responder, for example cache invalidation or fan-out queries. This decision fixes how Dispatch is chosen, how Unicast selects a Group, how a Broadcast call is delivered and collected, and how it interacts with retries and dedup. These items come from the former ledger section "Broadcast".

## Decision

- **L47.** Dispatch fixed per op in IDL (UNICAST|BROADCAST); callers don't choose.
- **L48.** Unicast group selection `ANY` (default, random among live groups) | `PREFERRED [g1,g2]` | `TARGETED` (call must name a group). TARGETED can be derived from tenant for tenant-pinned responders.
- **L49.** Broadcast reaches a membership snapshot at dispatch; zero groups → NO_RESPONDERS.
- **L50.** Only request-response ops can broadcast.
- **L51.** Caller receives stream of branch results tagged with group & per-branch outcome; SDK `collect()` helper.
- **L52.** Collect policy: `ALL`, `FIRST_OK` (cancel rest), `QUORUM(n)` (cancel rest). Cancellation is cooperative/optional — responders may ignore it.
- **L53.** Each branch retried independently.
- **L54.** Call-level outcome OK if collect policy satisfied else INCOMPLETE; branch outcomes always returned.
- **L55.** Dedup covers whole broadcast (caches full set of branch results).

## Consequences

- Dispatch is part of the Contract, so changing an operation between Unicast and Broadcast is a contract change subject to the breaking-change rules.
- The membership snapshot makes the set of branches deterministic per call; Groups joining later are not reached by that call.
- Cancelling the remaining branches after `FIRST_OK` or `QUORUM(n)` is best-effort, so Responders may still do work whose result is discarded.
- Per-branch retries and whole-call dedup records make broadcast state larger than unicast state.
