# 0403. A write that changed nothing is recorded as having had no effect

- Status: Accepted. Amends [0389](0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md), [0392](0392-deleting-a-contract-is-refused-while-an-op-of-it-is-in-use-and-names-the-ops.md)
- Date: 2026-12-15

## Context

The Backend says whether a cancel made its change: a finished call, or one already stopping, answers `Replay`.
A contract another node deleted first answers `Unchanged`. The bulk used this to count exactly; the single
cancel and the deletion dropped it and recorded `accepted` as if this operator had made the change, which left
the audit log naming two operators for one deletion and an operator for a call a party had cancelled.

## Decision

- The answer of `POST /calls/{id}:cancel` carries `made`, a boolean that is false when the call was finished or
  already stopping. Its other members are unchanged.
- The record of such a cancel, and of a deletion the Backend reported `Unchanged`, keeps outcome `accepted`
  (the attempt was authorised and made) and carries the detail `effect=none`. A write that changed something has
  no `effect` detail.
- `ContractDeleted` of the registry carries `made`, false when another node had deleted the contract by then.

## Consequences

- The audit log no longer names an operator as the author of a change another actor made.
- A client of the cancel can tell a replay from a first cancel.
