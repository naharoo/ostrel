# 0519. A result refused for good frees its attempt and a claimed invocation the node could not deliver gives its credit back

- Status: Accepted
- Date: 2026-12-15

## Context

The Session keeps an attempt in flight, and the registration's room and credits shrink with it, until the attempt ends. Two ways of ending were missed. A result the node refuses for good (a Backend failure that repeating cannot change, an unreadable record) is answered final, and the SDK forgets the attempt, but the node freed it only for an accepted result and the two refusals it knew by name. A claimed invocation the node could not deliver (streams it cannot read, an invocation it cannot build) was never heard of by the responder, which therefore never grants its credit back. Each lowered what the registration could be granted for the life of the Session.

## Decision

The node frees the attempt of every result except one it asked to have delivered again. For an invocation it claimed and could not deliver, the Session frees the attempt, returns the credit the claim spent as a grant of one credit would, and has the registration claim again. The attempt itself still ends by its lease in the Backend.

## Consequences

Neither case lowers the credits of a registration for good. A responder that never receives the invocation sees nothing of the return of the credit.
