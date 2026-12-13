# 0286. A dev node applies the attribute mappings of the configured issuer a token names and gives any other token the fixed mapping

- Status: Accepted. Amends [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md) and [0270](0270-a-dev-node-gives-the-user-it-reads-from-an-unverified-token-a-fixed-issuer.md), and the part of [0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md) that replaces `auth.user`
- Date: 2026-12-13

## Context

The maintainer's decision for the user of an `ostrel dev` node reads: the fixed default mapping (`subject` from `sub`, no issuer trust) applies "when no configured issuer matches" the token. [§5.2](../spec/05-binary-subcommands.md) says the same in its non-`[SD]` clause, "attribute mappings still apply if configured". [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md) §3 went further than that: it kept `auth.user` ignored in dev, so no issuer ever matched and the fixed mapping always applied. That is wider than the decision, and it leaves a developer unable to see the tenancy, quotas and dedup scopes a configured issuer's mapping gives in production (a tenant that comes from a user attribute, for one), which is what [0270](0270-a-dev-node-gives-the-user-it-reads-from-an-unverified-token-a-fixed-issuer.md) says a dev node is for.

Nothing prevents it: a dev node's config check already builds the issuers of `auth.user` (it compiles their mappings and holds a key-set cache per issuer that nothing fetches from), and a dev node warms no key set.

## Decision

1. **A dev node keeps the `auth.user` of its config.** `auth.user` is no longer one of the sections a dev node replaces and its banner no longer names it as ignored.
2. **The unverified path applies the mapping of the configured issuer the token's `iss` names**, to the claims as they are: the attributes its mappings give, `issuer` set to its configured `iss`, `issuer_name` to its name, and its `required_attributes` enforced as in production. No signature, audience, algorithm or time claim is read, and no key is fetched.
3. **A token that names no configured issuer (no `iss`, a non-string `iss`, or an issuer the config does not list) gets the fixed mapping of [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md) §2 and [0270](0270-a-dev-node-gives-the-user-it-reads-from-an-unverified-token-a-fixed-issuer.md)**: `subject` from `sub` and the issuer `ostrel:unverified-claims`.
4. The constructor stays `UserAuth::unverified_claims`, named only where [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md) §1 allows; it now takes the configured issuers. Everything else of 0262 and 0270 stands.

## Consequences

- A developer who configures an issuer sees its mappings, and the tenant and quota keys they feed, in dev as in production; one who configures none sees what they saw before.
- A token that names a configured issuer is mapped though nobody signed it, so in dev anyone can be any user of that issuer. That is what a dev node's unverified path already allowed (any `sub`), and the banner says so.
- A dev node with an `auth.user` whose `jwks_uri` is unreachable is unaffected: no key set is fetched.
