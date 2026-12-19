# 0805. The sign-in against a real Keycloak is proven by the opt-in scenarios, run by the maintainer before a release, and not by CI

- Status: Accepted
- Date: 2026-12-19

## Context

The sign-in of the UI and of `ostrel ctl` is proven against a fake OIDC issuer that is strict within its scope. The scenarios of `m8_keycloak` ([ADR 0782](0782-the-scenarios-against-a-real-keycloak-are-opt-in-sign-in-by-the-password-grant-and-the-published-key-set-alone-decides.md)) prove user tokens of a real Keycloak (RS256, a rotated key set, a retired key published or withdrawn), and run only where `OSTREL_E2E_KEYCLOAK=1` is set. Not run: a real issuer's tokens as control tokens (`auth.control` issuers, `ui.issuer`), the authorization-code login with PKCE of the UI and of the CLI against Keycloak, and any login against Okta or Entra.

## Decision

- CI does not enable the Keycloak scenarios. A real-issuer container adds an image pull and a slow start to every pull request for a path that changes with the issuer and not with the code, and a flake there would block merges for a cause outside this repository.
- The scenarios are the pre-release check: they are run by the maintainer, with `OSTREL_E2E_KEYCLOAK=1`, before a tag, and `docs/guide/operations.md` lists the run among the release steps.
- Not built, and not claimed: control tokens of a real issuer, the PKCE login in a real browser, Okta and Entra. Their code paths are proven by the fake issuer's strict scope, by the unit proofs with forged and wrong-audience tokens and by `m7_ui` and `m7_ctl_login`; what a real issuer adds (its own key rotation for the control `JwksCache`, its redirect rules) is the risk accepted, and the first sign-in against a new issuer is the operator's own test of their issuer.
- The row is deleted.

## Consequences

Merges are not gated on a third party's container. A defect that only a real issuer shows is found at the pre-release run or at the first real sign-in, which this ADR names as the accepted cost.

## Alternatives considered

- A scheduled CI job: it runs without anyone reading it and fails for causes of the issuer's image; the pre-release run is read by the person who tags.
