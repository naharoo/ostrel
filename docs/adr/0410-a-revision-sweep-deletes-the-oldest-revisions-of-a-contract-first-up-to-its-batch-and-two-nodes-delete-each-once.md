# 0410. A revision sweep deletes the oldest revisions of a contract first, up to its batch, and two nodes delete each once

- Status: Accepted
- Date: 2026-12-15

## Context

The `Audit` sweep is bounded by a batch and idempotent. A revision sweep must be bounded the same way and must not fail when two nodes sweep at once.

## Decision

- A run deletes at most `batch` revisions, the oldest of a contract first. The memory adapter visits contracts and takes the revisions replaced earliest first across them; the Redis script visits contracts in the order of the contracts log and the revisions of one contract oldest first. The order across contracts is not part of the contract of the sweep, and no conformance test pins it.
- Each Backend runs a sweep as one atomic step (the memory mutex, one Lua script), so two nodes sweeping at once delete each revision once and the second counts what is left.
- The run reports how many revisions it deleted; a run that finds nothing past its bound reports zero.

## Consequences

- The Redis script reads every contract's revision list in one run, which is linear in the contracts and their stored revisions; that is small beside the count of calls, and a run that has met its batch stops. A large number of contracts would need an index of the contracts that have revisions beyond the count; `docs/DEFERRED.md` records it.
