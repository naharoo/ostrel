# 0389. An operator's cancel is a use case of its own that no call rule judges

- Status: Accepted. Amended by [0401](0401-a-write-of-the-admin-api-and-its-audit-record-are-one-unit-the-request-does-not-own.md), [0402](0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md), [0403](0403-a-write-that-changed-nothing-is-recorded-as-having-had-no-effect.md), [0406](0406-an-operators-cancel-names-the-control-subject-with-a-prefix-a-client-id-may-not-have.md)
- Date: 2026-12-14

## Context

A party of a call cancels it under the op's `authz.cancel` rule, seen through its Listener's `expose`. A control-plane user with the role `operator` or `admin` can always cancel, so none of those judges the cancel an operator makes, and the call is not read first. The record and the audit log keep who asked; for an operator that is the subject of the verified bearer token. The spec gives no JSON shape for the answer.

## Decision

- `ostrel-core::operator_cancel` holds the use case: one Backend `cancel` by call id, with the operator's subject as `by` and the reason. It reads nothing and applies no rule, and shares nothing with `Cancellations`, which is the use case of a party.
- `POST /calls/{id}:cancel` is the verb POST on `/calls/{id}`, with the `:cancel` the path must end in read by the handler; a POST to a call's path that is not a cancel, an id that does not parse and an id nobody holds are all a 404 `no call has this id`. The body is `{"reason": "…"}` and nothing else: no reason, a reason that is not text, an unknown member or a reason over 256 characters is a 400 naming it.
- The answer is the call's status as the cancel leaves it, from what the Backend answered: `{"callId", "state": "COMPLETED", "outcome"}` when the call is finished (also when it finished before, which cancels nothing), and `{"callId", "state": "RUNNING", "cancelRequested": true}` while an attempt is stopping.
- Every write is audited whether it is allowed or refused. An accepted cancel is `call.cancelled` with outcome `accepted`, the call id as target and the reason as its detail. A cancel the route refused after its role was granted (a body, an id no call has, a Backend that did not answer) is `call.cancelled` with outcome `denied` and what refused it as its detail. A role that did not suffice is `control.denied` from the gate, whose detail names the verb and the path, that is the action and the target.

## Consequences

A cancel an operator makes cannot be refused by a rule an op's author wrote, and leaves the operator's name on the call's record. The cancel mark on a call an attempt never claimed also names the operator. The answer never carries a payload or a Responder's text beyond what `GET /calls` shows of an outcome. A Backend failure may leave the call cancelled when the answer was lost; the audit record says the cancel was not confirmed.
