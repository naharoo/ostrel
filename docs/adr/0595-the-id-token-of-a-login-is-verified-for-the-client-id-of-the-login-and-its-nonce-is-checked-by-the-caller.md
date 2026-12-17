# 0595. The ID token of a login is verified for the client id of the login and its nonce is checked by the caller

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 19 says the ID token is verified by the control issuer's key-set cache with `aud` equal to `auth.control.ui.client_id`. The issuer's `audiences` are those of bearer tokens (`ostrel-control`), and an ID token must not be accepted as a bearer token or the reverse.

## Decision

`TokenIssuers::verify_id_token(issuer name, token, audience, now)` finds the issuer by its configured name, checks the algorithm, the signature and the registered claims (`iss`, `exp`, `nbf`, `iat`, the clock skew of the issuer) against the client id as the only audience, and maps the claims with the issuer's `attributes`; it returns the attributes and the `nonce` claim, and the caller compares the nonce with the login's in constant time. The code is exchanged by `grant_type=authorization_code` with the PKCE verifier, as `client_secret_basic` when `client_secret_env` or `_file` is set and with `client_id` in the body when the client is public. The issuer's endpoints come from its discovery document, which must name the issuer exactly and offer both endpoints over https or on this machine (as ADR 0417); they are read once and kept for the life of the node.

## Consequences

A bearer token cannot be used to sign in and an ID token cannot be used on the Admin API, since the audiences differ. A change of an issuer's endpoints needs a restart.
