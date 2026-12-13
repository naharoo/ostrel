# 0274. A dev node validates its config as one that reads user tokens unverified

- Status: Accepted. Amends [0271](0271-a-listener-that-takes-user-auth-alone-needs-a-user-issuer-the-config-names.md)
- Date: 2026-12-13

## Context

[0271](0271-a-listener-that-takes-user-auth-alone-needs-a-user-issuer-the-config-names.md) refuses a listener that takes user auth alone (`require_client_auth: false`, `accept_user_auth: true`) where `auth.user` names no issuer, because a node that verifies user tokens with no issuer refuses every one. It said that "a dev node ignores `auth.user` and builds its own listener, so the rule does not touch it". That was false. A dev node keeps the listeners of its settings file and replaces `auth.user` with none ([0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md), [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md)), so the structural validation that runs on the replaced config reported `NeedsSection` for `auth.user` on a listener of a file that started before the rule, and that dev node read unverified user tokens on it ([0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md)). No test ran a dev node with a public listener.

## Decision

1. **Structural validation takes how the node reads user tokens**: `ClusterConfig::validate_for(UserTokens)`, where `UserTokens::VerifiedByIssuers` is what `validate` means and `UserTokens::ReadUnverified` is a node that reads the claims of a user token as they are.
2. **Where no token is verified, no issuer is needed**: a listener that takes user auth alone is not asked for `auth.user` under `ReadUnverified`. A listener that takes neither kind of auth keeps the violation of [0261](0261-a-listener-that-takes-no-client-auth-and-no-user-auth-is-a-structural-violation.md), in every mode.
3. **The dev composition path says it**: `CheckedConfig::of_reading(.., UserTokens::ReadUnverified, ..)` is what a dev or embedded node checks its settings with. `serve`, `config check` and `migrate` keep `UserTokens::VerifiedByIssuers`.

## Consequences

- A dev node starts on every file it started on before [0271](0271-a-listener-that-takes-user-auth-alone-needs-a-user-issuer-the-config-names.md), and serves a user-token call on its public listener; a test runs one.
- The sentence of [0271](0271-a-listener-that-takes-user-auth-alone-needs-a-user-issuer-the-config-names.md) that the rule does not touch a dev node is corrected in that ADR's Consequences to what is true.
- The rule of [0271](0271-a-listener-that-takes-user-auth-alone-needs-a-user-issuer-the-config-names.md) for a node that verifies is unchanged.
