# 0616. A deregistration says whether it removed a live registration

- Status: Accepted. Amends [0430](0430-two-operators-racing-a-forced-removal-both-get-an-accepted-record.md)
- Date: 2026-12-17

## Context

[ADR 0430](0430-two-operators-racing-a-forced-removal-both-get-an-accepted-record.md) left it written that `deregister` says nothing of whether it removed anything, so two operators racing the removal of one registration both found it in the listing, both deregistered and both were told it was removed. It named the stage that next changes the Backend port as the owner.

## Decision

- `Backend::deregister` answers `Deregistration`: `Removed` when it removed a registration whose lease had not ended, `Absent` for an id nobody made, one removed already and one whose lease had ended (a lapsed registration still stored is deleted all the same). Both adapters compute it from what they already knew for the membership notification.
- The forced removal of the control plane answers by it: the operator whose deregistration the Backend answers `Removed` gets the registration it found; one who is answered `Absent` is told no registration has that id, as for an id nobody holds, and the record is the refusal.
- Conformance first: F411.

## Consequences

The duplicate `registration.force_removed` record is gone. The listing that finds the registration stays, since the answer names what was removed.
