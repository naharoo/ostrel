# 0617. The deletion of a contract checks the use of every revision's ops and deletes in one Backend step

- Status: Accepted. Amends [0392](0392-deleting-a-contract-is-refused-while-an-op-of-it-is-in-use-and-names-the-ops.md)
- Date: 2026-12-17

## Context

[ADR 0392](0392-deleting-a-contract-is-refused-while-an-op-of-it-is-in-use-and-names-the-ops.md) asked about the ops of the latest revision and then wrote, in two steps. A registration or an admission moves no contract sequence, so one landing between the check and the write was not seen, and an op an earlier revision dropped could still have a call.

## Decision

- `Backend::delete_contract(package, expect_seq, ops)` replaces the method that deleted without a check, and answers `ContractDeletion`: `Decided(PutRevision)` as a revision write is decided, or `InUse { ops }` naming the ops of `ops` that a registration with a live lease serves or that have a call that is not terminal. `ops` is every op of every revision the caller read.
- The order of the answers is the sequence's: an unknown package is `Invalid`, a contract deleted already is `Unchanged`, a stale sequence is a mismatch, and only a deletion that would be written asks about use. A refusal deletes nothing and moves nothing.
- Both adapters check and delete in one step (a lock in memory, one script on Redis), so a registration or a call admitted while the deletion runs is either seen by the check or comes after the deletion.
- The registry reads the ops of every revision the Backend holds (a revision that cannot be read refuses the deletion with its number, never a guess) and passes them with the sequence of its sync; a push that moved the sequence is the existing mismatch and is checked once more.
- Conformance first: F412 to F415.

## Consequences

A deletion costs a read of each revision of the contract, loaded once per node. An op named by the caller and served by nothing refuses nothing. The check no longer reads the calls of an op through the listing: Redis walks the op's index of calls in flight in batches, memory its counts.
