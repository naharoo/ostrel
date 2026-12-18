# 0782. The scenarios against a real Keycloak are opt-in, sign in by the password grant, and the published key set alone decides

- Status: Accepted
- Date: 2026-12-18

## Context

Everything the end-to-end suite knew of an identity provider came from `ostrel_e2e::issuer::Issuer` and the testkit's fake OIDC issuer: ES256 or EdDSA, one key that never changes, no provider quirks. A node that verifies user tokens (`auth.user`) was never shown an RS256 token that a real provider signed, a key set a provider rotates, or a key a provider stopped publishing. The spec's key-set rules (`auth.user.jwks`: refresh every `refresh_interval`, a fetch for an unknown `kid` at most every `min_refetch_interval`) say nothing about a grace for a retired key.

## Decision

- `ostrel_e2e::keycloak` starts Keycloak 26.4 in a container, pinned by the digest of the multi-platform index, with one realm imported: a user with a password, one public client whose access tokens carry the audience the nodes require, one whose tokens carry another audience, and one RS256 signing key, the only RS256 key the import defines and the only key its published key set holds in the scenarios' runs; Keycloak may add secret keys of its own (such as an HS512 fallback for refresh tokens) that a key set does not publish. Keycloak names its issuer after the host it was reached at, so the `iss` of its tokens is the address the nodes reach.
- The scenarios (`m8_keycloak`) run only where `OSTREL_E2E_KEYCLOAK=1` is set; elsewhere each says on stderr that it was skipped and ends green. This is the one exception to "a test that needs Docker fails without it": a machine that has not opted in is not a machine without Docker, the container is large and takes seconds to start, and the choice is the maintainer's to make per machine or per pipeline. They run one at a time (nextest test group `keycloak`).
- A user signs in by the password grant of the realm's token endpoint, not by the login form. What is under test is the issuer's signatures and key set and the node's check of the token; a node is a resource server and cannot tell how a token was obtained, and a scripted form would add a Firefox and the authorization-code exchange to every scenario without adding a check of the node. The code-and-PKCE login of the UI and of `ostrel ctl` stays proven against the fake issuer alone (`docs/DEFERRED.md`).
- Keys are rotated and retired through the admin API (a second signing key of higher priority; the first made passive or deleted). The behaviour pinned: a node that holds only the old key admits a token of the new key (it fetches for the unknown `kid`); a key the realm retired but still publishes is trusted; a key the realm stopped publishing is refused `UNAUTHENTICATED` once the node has fetched the key set that lacks it. The node keeps no grace of its own for a retired key: the key set of its last fetch decides.
- The scenarios read the wall clock, which Keycloak's `exp` and the node's check read too. A node refreshes its key set by time only after an hour (out of reach), and asks for an unknown `kid` at once (`min_refetch_interval: 1ms`, the shortest the config accepts, always exceeded by the requests a rotation takes). Each scenario first has the node admit a token of the first key, so that the node holds that key set before the rotation.

## Consequences

- A change to the verification of RS256 tokens, to the audience check, to the refetch for an unknown `kid` or to the replacement of the key set is shown against a provider nobody here wrote, on any machine that opts in. A default `just e2e` on a machine that did not opt in does not run them; running them in CI is a pipeline change for the maintainer.
- The digest is changed deliberately to move to another Keycloak release; no result of the scenarios changes otherwise.
- The sign-in of the UI and of the CLI, and the quirks of Okta and Entra, remain unproven against a real provider.

## Alternatives considered

- Failing without the opt-in, as the browser tests do: refused, because the Keycloak scenarios would then make every run of the suite pull and start a second large image.
- Logging in through the form with the browser container: refused as above; it is the remainder for the UI login.
- Letting a node keep a retired key for a grace period: not in the spec, and a weaker guarantee than the issuer's own key set.
