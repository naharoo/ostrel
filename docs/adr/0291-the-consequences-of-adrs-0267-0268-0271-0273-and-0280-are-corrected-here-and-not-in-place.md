# 0291. The consequences of ADRs 0267, 0268, 0271, 0273 and 0280 are corrected here, and not in place

- Status: Accepted. Amends [0267](0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md), [0268](0268-a-caller-is-anonymous-only-when-neither-a-client-nor-a-user-identified-it.md), [0271](0271-a-listener-that-takes-user-auth-alone-needs-a-user-issuer-the-config-names.md), [0273](0273-the-memory-adapter-keeps-a-forwarded-token-in-one-place-and-no-port-operation-returns-it-once-the-call-is-terminal.md) and [0280](0280-the-redis-layout-is-version-2-because-the-call-hash-holds-a-forwarded-token-and-layout-1-migrates-to-it.md)
- Date: 2026-12-13

## Context

Five accepted ADRs of this milestone had a sentence of their Consequences edited in place when a later fact made it wrong or stale. An accepted ADR is immutable apart from its Status line, so the original sentences are restored and each correction is stated here.

## Decision

1. **0267**: its Consequences say a token outliving its call can only come from an ending that skips the clearing step. A copy the ending does not clear is the other cause, and F347 to F354 did not pin that no port operation returns the token once the call is terminal; [0273](0273-the-memory-adapter-keeps-a-forwarded-token-in-one-place-and-no-port-operation-returns-it-once-the-call-is-terminal.md) adds it.
2. **0268**: its Consequences ask the maintainer to confirm the narrowing of decision 3. The maintainer confirmed it on 2026-12-13 (decision 12 of M4); the request is answered.
3. **0271**: its Consequences say a dev node ignores `auth.user` and builds its own listener, so the rule does not touch it. A dev node keeps the listeners of its settings file ([0274](0274-a-dev-node-validates-its-config-as-one-that-reads-user-tokens-unverified.md)), and since [0286](0286-a-dev-node-applies-the-attribute-mappings-of-the-configured-issuer-a-token-names-and-gives-any-other-token-the-fixed-mapping.md) keeps its `auth.user` too; the rule does not refuse a dev node because [0274](0274-a-dev-node-validates-its-config-as-one-that-reads-user-tokens-unverified.md) does not ask it for an issuer.
4. **0273**: its Consequences say a branch of a Broadcast that has ended may hand out a token in Redis to a claim sent again. [0281](0281-a-conformance-code-claims-only-what-it-observes-and-a-branchs-token-is-held-until-the-call-ends.md) made it none in both adapters, and F358 pins it.
5. **0280**: its Consequences say the rollout order closes the window in which a node of the earlier release ends a call without deleting its token. It narrows the window to the nodes of the earlier release still running; nothing is deployed on layout 1, so none is.

## Consequences

The record of each ADR is as accepted, with its corrections in one place.
