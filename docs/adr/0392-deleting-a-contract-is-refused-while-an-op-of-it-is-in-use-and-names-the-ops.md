# 0392. Deleting a contract is refused while an op of it is in use, and names the ops

- Status: Accepted. Amended by [0401](0401-a-write-of-the-admin-api-and-its-audit-record-are-one-unit-the-request-does-not-own.md), [0402](0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md), [0403](0403-a-write-that-changed-nothing-is-recorded-as-having-had-no-effect.md), [0405](0405-a-write-body-over-the-limit-is-413-a-body-not-sent-as-json-is-415-and-the-in-use-refusal-is-a-problem.md); [0617](0617-the-deletion-of-a-contract-checks-the-use-of-every-revisions-ops-and-deletes-in-one-backend-step.md)
- Date: 2026-12-14

## Context

`DELETE /contracts/{pkg}` (admin) deletes a contract and all its revisions, on the same conditions as removing an rpc in a new revision: no op with a live registration and no non-terminal call. The deletion is recorded in the audit log and the global change sequence, which the Backend's `delete_contract` with an expected sequence gives it.

## Decision

- `ostrel-registry::pipeline::delete_contract` reads the node's latest revisions, takes the ops of the contract's latest revision, asks the same `ops_in_use` a push does, and refuses while any is in use: 409 `urn:ostrel:control:conflict` with `detail` `the contract's ops are in use: …` and `ops`, the ops in use in op order. Older revisions' ops are not asked about: an op was removed from the contract only while it was not in use, and no call is admitted to an op no revision has.
- The deletion is written with the sequence the check was made against. A sequence another write moved is checked again once, then a 409 `another push or deletion changed the contracts twice while this one ran; try again`, as a push gives up. A contract another node had deleted by then is deleted: the Backend answers it unchanged, and the operator got what they asked for.
- An unknown or malformed package is a 404 `no contract has this package`. A Backend that did not answer is a 503, and any other Backend failure a 500 whose cause stays in the node.
- The answer is `{"package", "revision"}`, the last revision the contract had. The node that made the deletion no longer holds the contract when it returns; the other nodes follow it through the change notification.
- Accepted, it is audited `contract.deleted` with the package as target and the last revision as detail; every refusal above is a `denied` record with its reason.

## Consequences

A call admitted between the check and the write is not stopped by the deletion: the check and the write are not one atomic step in the Backend, as a push's check of an op's removal is not. Such a call finds no op once the nodes follow the change and ends as a call to an unknown op does. An operator who wants a contract gone while it is in use cancels its calls and removes its registrations first, which the rest of this API does.
