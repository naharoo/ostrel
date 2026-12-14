# 0394. A URL field that is not a secret may not carry credentials

- Status: Accepted
- Date: 2026-12-15

## Context

`GET /config` and the config hash show every plain string of the effective config. Eleven keys hold a URL as a plain string: `control.public_url`, `observability.otlp.endpoint`, `auth.client.issuer`, `auth.client.token_endpoint`, the `issuer` and `jwks_uri` of `auth.client.federation[]`, `auth.user.issuers[]` and `auth.control.issuers[]`, and `jwks_uri` of a client's `private_key_jwt` method. Nothing refused `https://user:pass@host`, so a credential written there would be served to an admin and hashed.

## Decision

Config check refuses a userinfo (`user:pass@`, `user@`, `:pass@`) in the authority of each of these keys, with the violation `must not carry credentials (`user:password@`): a secret is read from an `_env` or `_file` key, and a URL that is not one is shown in the effective config`, on the key it names (`auth.control.issuers[1].jwks_uri`). An `@` after the authority, in the path, the query or the fragment, is accepted. A value without `://` has no authority and is left to the checks it already has. The keys are the URL fields of the schema; a new URL field is added to the list of the test that names them.

## Consequences

A node whose config carries credentials in one of these URLs no longer starts, which is the intent: the credential moves to a key that is a reference. The Redis `url` is a secret reference already and is not covered.
