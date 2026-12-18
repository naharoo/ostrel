# 0391. A forced removal is found in the live listing, answers what it removed and bars nothing

- Status: Accepted. Amended by [0401](0401-a-write-of-the-admin-api-and-its-audit-record-are-one-unit-the-request-does-not-own.md), [0402](0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md), [0407](0407-a-forced-removal-leaves-the-attempts-in-flight-to-their-leases-and-makes-no-new-claim.md), [0430](0430-two-operators-racing-a-forced-removal-both-get-an-accepted-record.md); [0626](0626-a-forced-removal-bars-nothing-and-the-prefix-of-an-operators-cancel-stays.md)
- Date: 2026-12-14

## Context

`DELETE /registrations/{reg_id}` force-deregisters a registration; the owning Session learns at its next heartbeat that its lease is gone (`HeartbeatAck` `live=false`). The Backend's `deregister` is idempotent and answers nothing about an id it does not hold, and the Backend has no read of one registration by id. The spec does not say whether the removal bars the instance from registering again.

## Decision

- The removal is `ostrel-core::registration_removal`: it pages the Backend's live `registrations` (500 at a time) for the id, and deregisters it only when it finds it. An id no live registration has, including one whose lease ran out, is a 404 `no registration has this id` and nothing is deregistered. An id that is not a registration id is the same 404.
- The answer is what was removed, `{"regId", "clientId", "group", "ops"}`, so an operator sees which instance went; the record keeps the same as `client`, `group` and `ops` of an accepted `registration.force_removed`, with the registration id as target. A refused removal (an id nobody holds, a Backend that did not answer) is a `denied` record with the reason.
- **The removal does not stick.** The Session may register again, with the same registration id or a new one, and serve again; nothing is stored that bars it. A removal is a push of the Session's state to what the operator wants now, not a ban; the maintainer decides whether it should become one ([DEFERRED](../DEFERRED.md)).
- A registration that ends between the listing and the deregistration is removed as the Backend removes any: the answer says it was removed, which was true when the listing showed it.

## Consequences

An operator cannot learn by this route that an id once existed. The listing scan costs one pass over the live registrations for a removal of an unknown id and half a pass on average for a known one; a node with very many registrations pays that on a rare operator action. A Session that re-registers at once undoes the removal, which is the reason the question of barring is left to the maintainer.
