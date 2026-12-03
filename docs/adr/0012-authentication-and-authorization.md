# 0012. Authentication and authorization

- Status: Accepted. Attach/cancel authorisation extended by [0038](0038-attach-and-cancel-by-creating-client.md)
- Date: 2026-12-03

## Context

Every Call involves a client identity and optionally an end-user identity, and the Control plane needs its own operator identities. Ostrel must authenticate all three, turn their claims into attributes usable by authorisation, dedup, quotas and routing, and decide what Responders see. These items come from the former ledger section "Auth".

## Decision

- **L91.** Three auth surfaces, all OIDC: Client auth (Ostrel = authorization server), User auth (Ostrel = resource server, JWKS in config), Control auth (Ostrel = resource server).
- **L92.** Two identities per call: client identity (JWT at connect) + optional on-behalf-of user JWT per call.
- **L93.** User auth: per-issuer config (issuer, jwks_uri, audiences, clock skew); JWKS cached, refreshed, refetch on unknown kid rate-limited; CEL attribute mappings normalize claims into a common attribute set (subject, tenant, roles…) usable by authz, dedup scope, quotas, routing, audit, trace/log attrs (opt-in, PII), forwarding to responders. Control auth can use same mapping for roles.
- **L94.** Authorization rules in CEL in IDL options; can read request fields; compiled/type-checked at registration; cluster config supplies defaults (e.g. deny if no rule).
- **L95.** `authz.serve` rule for responders (who may register for op and in which groups; `group` available).
- **L96.** Responders receive verified claims/attributes of both identities by default, not raw tokens; raw token forwarding opt-in per op (`forward_token: true`).
- **L97.** Control plane roles: viewer, operator (cancel calls, manage registrations), admin (contracts, policies); OIDC login with claim → role mapping.
- **L98.** Client auth: client credentials grant only (no refresh tokens; SDK re-requests); token endpoint + discovery (`/.well-known/openid-configuration`, `jwks.json`).
- **L99.** Client auth methods v1: generic **federated client assertions (RFC 7523)** with trusted external issuers + CEL mapping claims → client_id (k8s ServiceAccount federation is a documented preset; projected token with `audience: ostrel`; RBAC note); `private_key_jwt`; `client_secret` (argon2 hash). mTLS deferred.
- **L100.** Access tokens short-lived JWT (default 15 min, configurable), carry client_id + client labels (`client.*` in CEL).
- **L101.** Client registry defined in ConfigMap file (no raw secrets; secret hash or env ref); restart to change; UI overrides later.
- **L102.** Signing keys provided via env var (mounted from k8s Secret) plus `_FILE` variant; multiple keys: `active` + `verify_only`; documented rotation procedure.
- **L103.** Token validation checks client registry (present & enabled) on every connect and re-auth; disabling + restart rejects still-valid tokens; no separate revocation mechanism.
- **L104.** Long-lived connections re-authenticate before token expiry, else closed; in-flight calls not killed.
- **L105.** Multi-tenancy: single backend; tenant is an extracted attribute from JWT(s) (configurable CEL, e.g. user tenant falling back to client label); no per-tenant backends; no `tenant: "*"`. Responders not tenant-bound.

## Consequences

- Ostrel is itself an OAuth 2.0 authorization server for clients, which adds key management, discovery endpoints and a token endpoint to the attack surface.
- CEL is the single expression language for attribute mapping, authorisation, quota keys and tenant resolution, and every expression is type-checked before it runs.
- Revoking a client takes a config change and a restart; there is no instant revocation list.
- Responders see normalised attributes instead of tokens, which limits token leakage but means Responders cannot re-verify user tokens unless `forward_token` is enabled.
- Tenancy is logical only; isolation between tenants rests on correct CEL rules and attribute mapping.
