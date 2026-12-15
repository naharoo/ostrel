# 0508. The free credits of a group are what its registrations advertised, less what claims have used since

- Status: Accepted. Amends [0493](0493-the-cluster-counts-are-four-definitions-read-in-one-step.md)
- Date: 2026-12-15

## Context

[0493](0493-the-cluster-counts-are-four-definitions-read-in-one-step.md) defined `free_credits` as the credits the live registrations last advertised. The acceptance stage showed what that means to an operator: a Session that was granted two credits and handed two invocations still showed its capacity, and fell only when the node next renewed. A gauge named free credits has to fall when a claim uses one.

## Decision

`free_credits` by op and group is the sum, over the live registrations of the op in the group, of what each last advertised (its capacity at registration, or what the last renewal said) less the invocations claimed for it since, never below zero. A group with live registrations has an entry even at zero.

- The Backend counts the invocations each claim takes against its registration (`claimed` on the registration's hash in Redis, a field of the lease in memory), in the step that takes them: a replay of a claim takes none, a claim that takes nothing counts nothing.
- A renewal sets what the registration advertises and resets the count: the node's own credits are already net of its claims. Registering again a live registration keeps both; a registration that replaces a lapsed one starts at its capacity.
- What dispatch reads (`advertised_credits` of the members of an op, the registrations listing, the Admin API) is unchanged: the credits are approximate, and a group whose credits claims used up must not turn a call that may not wait away before its node has said so. F406 pins that.
- The port's signature is unchanged; the count is part of the Backend's state.

Conformance F406; F400 changes: it asserted that a claim leaves the credits as they were, and now asserts that the registration that claimed falls by one and the other stays.

## Consequences

The gauge never shows more than the registration advertised and falls at once with each claim, so it is at most as high as what the node would say; it rises again only at the node's next renewal, as a grant already did. A registration of a Session whose responder grants more credits than claims have used shows fewer free credits than it has until its next renewal.
