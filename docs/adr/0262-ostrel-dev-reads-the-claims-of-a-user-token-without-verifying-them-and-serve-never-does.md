# 0262. `ostrel dev` reads the claims of a user token without verifying them, and `serve` never does

- Status: Accepted. Amends [0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md). Amended by [0270](0270-a-dev-node-gives-the-user-it-reads-from-an-unverified-token-a-fixed-issuer.md): a dev node gives the user a fixed issuer, [0286](0286-a-dev-node-applies-the-attribute-mappings-of-the-configured-issuer-a-token-names-and-gives-any-other-token-the-fixed-mapping.md)
- Date: 2026-12-13

## Context

[§5.2](../spec/05-binary-subcommands.md) says a dev node parses on-behalf-of tokens without verifying their signature and uses their claims as they are. [0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md) deferred that until the data plane reads user tokens, and required that the work give dev mode its unverified path and add its line to the banner. 0086 also replaces the `auth.user` section of a dev node's config (it is listed among the sections a dev node ignores), so a dev node has no configured issuer whose attribute mappings could apply.

## Decision

1. **The unverified path is one constructor, used by the dev composition path only.** `UserAuth::unverified_claims()` in `ostrel-auth` builds the user auth of a dev node; `UserAuth::verified(..)` builds the one `serve` uses, and always verifies. `UserAuth::unverified_claims` is named only in its defining module, under `crates/ostrel/src/dev/` and in test code; a test scans the source tree for it, as for the other permissive constructors of 0086. No config key, flag or environment variable reaches it, and `serve` has no way to.
2. **The mapping is fixed.** A dev node maps a token's claims to the attribute `subject` from the claim `sub`, with no other attribute, no `issuer` attributes and no issuer trust. The token is parsed (it must be a JWT whose payload is a JSON object, or the call is `REJECTED/UNAUTHENTICATED`); its signature, expiry, issuer, audience and algorithm are not read. A token with no string `sub` gives no `subject`. This mirrors what a dev node does with any `client_id` it is told.
3. **The configured `auth.user` section stays ignored in dev**, as 0086 decided, so "an issuer that matches" never occurs and the default mapping always applies. [§5.2](../spec/05-binary-subcommands.md)'s "attribute mappings still apply if configured" is narrowed accordingly [SD]. A dev node's JWKS are never fetched or warmed.
4. **The banner says it**: a dev node accepts the claims of any user token as the user, unverified.
5. The `accept_user_auth` flag of a listener is honoured in dev as anywhere ([0260](0260-a-listener-that-accepts-no-user-auth-refuses-a-user-token-before-verifying-it.md)); an operator tries the refusal in dev as in production.

## Consequences

- A developer can call on behalf of a user with a hand-made unsigned token and exercise tenancy, quotas and dedup per user.
- The hole is as narrow as the other two of 0086 and is pinned the same way: by a source scan and by a test that a `serve` node refuses an unsigned user token.
- A developer who wants a configured issuer's mapping in dev cannot have it; the cost is one more thing dev does not model, and it is stated in the banner.

## Alternatives considered

- **Keeping `auth.user` in dev so its mappings apply.** Rejected: it contradicts 0086's decision that the auth sections of a file are ignored loudly, builds JWKS fetchers a dev node must not use, and widens a deliberate hole for a convenience.
