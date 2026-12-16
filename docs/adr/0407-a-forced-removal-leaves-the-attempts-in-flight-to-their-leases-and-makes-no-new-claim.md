# 0407. A forced removal leaves the attempts in flight to their leases and makes no new claim

- Status: Accepted. Amends [0391](0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md)
- Date: 2026-12-15

## Context

[ADR 0391](0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md)
decides that a forced removal removes the registration and bars nothing, and says what the answer holds. It does
not say what happens to the attempts that registration was running or to the claims it would have made.

## Decision

- `Backend::deregister` removes only the registration. A claim is made only if its Session holds the
  registration, so no new claim is made under the removed registration from the moment of the removal.
- An attempt already running under it continues under its own attempt lease and its result is accepted.
- The Session learns that the registration is gone at its next heartbeat acknowledgement, with `live=false`, and
  may register again.

## Consequences

- A forced removal stops the work a registration is given, and does not kill the work it is doing; an operator who
  wants a call stopped cancels it.
- The two halves are pinned by the end-to-end scenario of the forced removal, where the Backend is real.
