# 0270. A dev node gives the user it reads from an unverified token a fixed issuer

- Status: Accepted. Amends [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md). Amended by [0286](0286-a-dev-node-applies-the-attribute-mappings-of-the-configured-issuer-a-token-names-and-gives-any-other-token-the-fixed-mapping.md)
- Date: 2026-12-13

## Context

[0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md) §2 fixed the mapping of a dev node's user as the attribute `subject` from the claim `sub`, with "no `issuer` attributes". The default dedup scope expression ([§25](../spec/25-auth.md)) is `user:<issuer>|<subject>` whenever the user has a `subject`, and it reads `user.issuer`. A dev node's user had a subject and no issuer, so the expression failed for every call a user token rode on: the call ended `REJECTED/INVALID_ARGUMENT` ("the call's dedup scope could not be resolved"), and `ostrel dev` could not exercise tenancy, quotas or dedup per user, which is what 0262 set out to allow.

## Decision

1. **The user a dev node reads from an unverified token has the attribute `issuer`, whose value is the constant `ostrel:unverified-claims`** (`UNVERIFIED_ISSUER` in `ostrel-auth`), alongside `subject`. The token's own `iss` claim is not read: a dev node verifies nothing, so no issuer it names is vouched for.
2. **The constant cannot collide with a real issuer on the node that uses it.** A dev node has no configured token issuers (`auth.user` is ignored, [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md) §3), so no verified user of an issuer exists beside it, and a scope formed from it, `user:ostrel:unverified-claims|ann`, is never one a verified user's can be on that node. A dev node's state is in memory and dies with it.
3. **A token with no string `sub` still gives no attribute at all**, issuer included: no user is identified, and the call's scope falls back to the tenant, then the client, as for a call with no user token.
4. Everything else of 0262 stands.

## Consequences

- A call made on behalf of a user of an unsigned token is admitted on a dev node, and a developer sees per-user dedup scopes, quotas and tenancy as they will be in production, under one fixed issuer.
- Two developers' tokens naming the same `sub` are the same user on a dev node whatever their `iss` says; that is the cost of not trusting any claim.

## Alternatives considered

- **Mapping the token's own `iss` claim.** Rejected: it would make the scope read an unverified claim as if it were an issuer a node trusts, and it differs between tokens a developer writes by hand for no benefit.
- **Changing the default scope expression to tolerate a user with no issuer.** Rejected: the expression is the spec's, and a verified user always has an issuer.
