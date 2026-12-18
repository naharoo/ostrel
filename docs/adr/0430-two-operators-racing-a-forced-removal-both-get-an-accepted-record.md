# 0430. Two operators racing a forced removal both get an accepted record

- Status: Accepted. Amends [0391](0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md). Amended by [0616](0616-a-deregistration-says-whether-it-removed-a-live-registration.md)
- Date: 2026-12-15

## Context

[ADR 0391](0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md) finds
the registration in the live listing and then calls `deregister`, which is idempotent and answers nothing about
whether it removed anything. Two concurrent removals of one `reg_id` both see it live, both deregister, and both
answer 200 and record `registration.force_removed` as `accepted` without `effect=none`, where
[ADR 0403](0403-a-write-that-changed-nothing-is-recorded-as-having-had-no-effect.md) records a write that changed
nothing so.

## Decision

- Left as it is, and written down: reporting whether `deregister` removed anything is a change to the Backend
  port and to both adapters, with a conformance test first, which is more than a small change in this fix round.
- Until then, of two operators who race one removal both records say `accepted`; the second is not marked
  `effect=none`. The registration is gone in both cases and nothing else differs.

## Consequences

- The audit log may show a removal twice for one registration, within the window between the listing and the
  deregistration.
- A `deregister` that answers whether it removed closes this; `DEFERRED.md` carries the row.
