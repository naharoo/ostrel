# 25. Authentication & authorization

## 25.1 Surfaces

| Surface | Who | Ostrel's role | Token source |
|---|---|---|---|
| **Client auth** | workloads (callers, responders) | OAuth 2.0 **authorization server** (client credentials grant) and resource server for its own tokens | Ostrel-issued JWT access tokens |
| **User auth** | end users on whose behalf calls are made | **resource server** | external OIDC issuers (JWKS) |
| **Control auth** | operators, CI, CLI, UI, MCP clients | **resource server** (+ OIDC relying party for UI login) | external OIDC issuers (JWKS) |

All JWT validation: reject `alg: none` and all HMAC algorithms; accepted algorithms per issuer (default `RS256, PS256, ES256, EdDSA`) [SD]; validate `iss` exactly, `aud` contains a configured audience, `exp` and `nbf` with `clock_skew` (default 30 s), `iat` not in the future beyond skew.

## 25.2 Client auth (Ostrel as authorization server)

### 25.2.1 Endpoints (served on listeners with `serve_oauth: true` and on the control port)

| Endpoint | Description |
|---|---|
| `POST /oauth2/token` | RFC 6749 token endpoint, `grant_type=client_credentials` only. |
| `GET /.well-known/oauth-authorization-server` | RFC 8414 metadata. |
| `GET /.well-known/openid-configuration` | The same RFC 8414 document (L98). |
| `GET /.well-known/jwks.json` | Public keys of `active` + `verify_only` signing keys. |

Metadata fields: `issuer`, `token_endpoint`, `jwks_uri`, `response_types_supported: []` (REQUIRED by RFC 8414; empty because no authorization endpoint exists), `grant_types_supported: ["client_credentials"]`, `token_endpoint_auth_methods_supported: ["client_secret_basic", "client_secret_post", "private_key_jwt"]`, `token_endpoint_auth_signing_alg_values_supported`. Ostrel is **not** an OpenID Provider (it issues no ID tokens); the document served at `/.well-known/openid-configuration` (required by L98 for discovery) is the same authorization-server metadata, not full OP metadata. Client-credentials libraries only need `issuer`, `token_endpoint` and `jwks_uri`; strict OIDC RP libraries are not a supported use. No refresh tokens are issued; clients request new tokens with their credentials (SDKs do this automatically at ~2/3 of token lifetime).

The per-client and per-source limits of the token endpoint are one set for every listener and the control port, so a source that spends them on one port finds them spent on the others; the control port trusts no `X-Forwarded-For` unless its `control.trusted_proxies` lists the peer, and then takes the right-most hop that is not a trusted proxy, for the audit record's `ip`, the refusal log and the limit on refused credentials [SD] ([ADR 0322](../adr/0322-the-oauth-routes-of-the-control-port-share-the-limits-of-every-listener-and-trust-no-proxy.md), [ADR 0596](../adr/0596-control-trusted-proxies-names-the-proxies-whose-x-forwarded-for-the-control-port-believes.md)). On the control port a refused credential (a bearer token that does not verify, an `Authorization` header that is not a bearer token, a refused UI sign-in) spends one of its source's allowance of those limits, and a source over it is answered 429 with `Retry-After`; a valid token, a request with no credential and a 403 spend nothing [SD] ([ADR 0597](../adr/0597-a-credential-the-control-port-refuses-costs-its-source-one-of-the-refusals-the-token-endpoint-s-limits-allow-a.md)).

Errors follow RFC 6749 [§5.2](05-binary-subcommands.md) (`invalid_client` → 401, `invalid_request`, `unsupported_grant_type`, `invalid_scope`). The endpoint is rate-limited per client_id and per source IP (node-local, `auth.client.token_rate_per_second` and `auth.client.token_burst`, 20 req/s burst 40 when absent [SD]; the rate is at most 1,000,000 a second, the burst at most 10,000 and at most 60 seconds of the rate, and a zero or a larger value is refused by validation and again by the limiter's constructor [SD]). The source IP is the connection's peer, unless the peer is in the listener's `trusted_proxies`: then it is the right-most `X-Forwarded-For` hop that is not a trusted proxy (a malformed header counts as absent) [SD].

### 25.2.2 Client authentication methods

1. **Federated client assertion (RFC 7523 JWT bearer client assertion from a trusted external issuer)** — recommended default in Kubernetes.
   - Request: `client_assertion_type=urn:ietf:params:oauth:client-assertion-type:jwt-bearer`, `client_assertion=<external JWT>`, optional `client_id`.
   - Ostrel finds the federation entry whose `issuer` equals the assertion's `iss`, verifies signature (issuer JWKS), `aud` contains the entry's `audience`, `exp`/`nbf`, then evaluates the entry's optional `condition` (CEL bool over `claims`) and its `client_id` CEL expression (string over `claims`). The resulting client_id MUST exist in the client registry with this federation entry listed in its `methods.federation`, and be enabled. If a `client_id` parameter was sent, it MUST equal the mapped value.
   - **Kubernetes preset** (documented example): pods mount a projected ServiceAccount token with `audience: ostrel` and `expirationSeconds: 3600`; the SDK reads it from `/var/run/secrets/ostrel/token` [SD path, configurable] on every token request. Federation entry: `issuer` = the cluster's service-account issuer (e.g. `https://kubernetes.default.svc.cluster.local`, or the EKS/GKE/AKS OIDC issuer URL), `jwks_uri` = the cluster JWKS endpoint (in-cluster `https://kubernetes.default.svc/openid/v1/jwks` with the cluster CA, which may require binding the ClusterRole `system:service-account-issuer-discovery` to Ostrel's service account; or the public OIDC JWKS URL of managed clusters), `client_id: "claims.sub"` → `system:serviceaccount:<ns>:<sa>`. The same mechanism covers GitHub Actions OIDC, cloud workload identity, etc.
2. **`private_key_jwt`** (RFC 7523 [§2.2](02-glossary.md) / OIDC client authentication): assertion with `iss = sub = client_id`, `aud` = token endpoint URL, issuer or the URL the listener that took the request serves the token endpoint at (from its configuration, never from `Host`) [SD] ([ADR 0672](../adr/0672-the-url-a-listener-serves-the-token-endpoint-at-is-an-audience-of-a-client-assertion-beside-the-endpoint-and-the-issuer.md)), `exp` ≤ 5 min in the future, `iat` at most 10 s ahead of the node's clock [SD] ([ADR 0671](../adr/0671-an-iat-of-a-client-assertion-may-be-ten-seconds-ahead-of-the-nodes-clock-and-nothing-else-gets-leeway.md)), `jti` required. Verified against the client's registered public JWKS (inline) or `jwks_uri` (fetched and cached). Replay: `jti` cached node-locally until `exp`, remembered after the client's rate limit is spent so a throttled assertion may be sent again [SD] ([ADR 0670](../adr/0670-the-jti-of-an-assertion-is-used-up-after-the-clients-bucket-is-spent-so-a-throttled-assertion-may-be-sent-again.md)) [SD; cross-node replay within the ≤ 5 min window is an accepted limitation].
3. **`client_secret`** (`client_secret_basic` or `client_secret_post`): verified against an argon2id PHC hash from the registry (`hash` inline — hashes are not secrets — or `hash_env`/`hash_file`). Recommended for dev/legacy only.

mTLS client authentication is out of scope: a data listener whose config names `tls` terminates TLS itself and asks no client certificate ([§7](07-configuration.md)), and one without it serves plaintext, as behind a mesh or an ingress that terminates TLS before Ostrel.

### 25.2.3 Client registry (config file)

```yaml
auth:
  client:
    issuer: https://ostrel.internal.acme.com    # `iss` of issued tokens; token_endpoint = issuer + /oauth2/token unless token_endpoint set
    audience: ostrel-prod                       # `aud` of issued tokens; [SD] default = cluster.name
    token_ttl: 15m                              # default 15m
    signing_keys_env: OSTREL_SIGNING_KEYS       # or signing_keys_file
    federation:
      - name: k8s
        issuer: https://kubernetes.default.svc.cluster.local
        jwks_uri: https://kubernetes.default.svc/openid/v1/jwks
        jwks_ca_file: /var/run/secrets/kubernetes.io/serviceaccount/ca.crt
        jwks_bearer_token_file: /var/run/secrets/kubernetes.io/serviceaccount/token   # optional
        audience: ostrel
        condition: "claims.sub.startsWith('system:serviceaccount:')"
        client_id: "claims.sub"
    clients:
      - id: "system:serviceaccount:payments:billing-worker"
        enabled: true
        labels: { team: payments, tenant: acme, env: prod }
        methods:
          federation: [k8s]
      - id: legacy-batch
        labels: { team: data }
        methods:
          client_secret: { hash: "$argon2id$v=19$m=19456,t=2,p=1$…" }
      - id: partner-gateway
        methods:
          private_key_jwt: { jwks_uri: https://partner.example.com/jwks.json }
    clients_files: [/etc/ostrel/clients/*.yaml]   # optional extra files, same schema (list of clients)
```

Changes require a restart (no hot reload in v1).

### 25.2.4 Issued access tokens

JWT per RFC 9068: header `{alg: EdDSA (default) | ES256, kid, typ: "at+jwt"}`; claims `iss`, `sub` = client_id, `client_id`, `aud`, `iat`, `nbf`, `exp` (= iat + token_ttl), `jti`, `ostrel_labels` (the client's labels at issuance). On validation, Ostrel uses **current registry labels** (authoritative) for `client.labels` in CEL; the token copy is informational.

### 25.2.5 Signing keys

- Provided via env var (`signing_keys_env`, typically from a k8s Secret) or file (`signing_keys_file`). Format:
  ```json
  {"keys":[
    {"kid":"sk-2026-12","status":"active","jwk":{"kty":"OKP","crv":"Ed25519","d":"…","x":"…"}},
    {"kid":"sk-2026-09","status":"verify_only","jwk":{"kty":"OKP","crv":"Ed25519","x":"…"}}
  ]}
  ```
- Exactly one `active` key (signs); any number of `verify_only` keys (validate only; published in JWKS). `ostrel keygen --kind signing` generates entries.
- **Rotation procedure** (documented in ops guide): (1) add the new key as `verify_only`, rolling restart (all nodes now accept it); (2) promote it to `active` and demote the old key to `verify_only`, rolling restart; (3) after `token_ttl` + clock skew has passed, remove the old key, rolling restart.

### 25.2.6 Validation on the data plane

On every `Invoke`/`Attach`/`Cancel`/`GetCall` RPC start, every `Session` start and every `ReAuth`, and every HTTP request: verify signature with local keys, `typ`, `iss`, `aud`, time claims; then check the **client registry**: client exists and `enabled`. A disabled/removed client is rejected immediately after the restart that applied the change, even with an unexpired token (no separate revocation mechanism). Long-running `Invoke` streams are validated at start only; `Session`s must `ReAuth` before token expiry ([§18.1](18-responders.md)).

## 25.3 User auth (on-behalf-of)

```yaml
auth:
  user:
    issuers:
      - name: keycloak
        issuer: https://kc.acme.com/realms/main
        jwks_uri: https://kc.acme.com/realms/main/protocol/openid-connect/certs   # optional; else OIDC discovery
        audiences: [ostrel-api]
        algorithms: [RS256, ES256]
        clock_skew: 30s
        attributes:                       # CEL over `claims`; result types: string | list<string> | bool | int
          subject: "claims.sub"
          tenant:  "claims['https://acme.com/tenant']"
          roles:   "claims.realm_access.roles"
          scopes:  "claims.scope.split(' ')"
          email:   "claims.email"
        required_attributes: [subject]
    jwks:
      refresh_interval: 10m               # periodic refresh
      min_refetch_interval: 30s           # refetch on unknown kid at most this often per issuer
      fetch_timeout: 5s
```

- The issuer is selected by the token's `iss` (read before verification, then verified against that issuer's keys only).
- A token whose signature verified is kept by a digest of it, at most `auth.token_cache.capacity` of them, until its `exp`; the entries are dropped when the keys of an issuer change, and a token that fails verification is never kept [SD].
- **Automatic attributes**: `issuer` (the validated `iss`) and `issuer_name` (the config `name`) are always set; mappings cannot override them.
- **Attribute mapping**: each attribute expression is evaluated with `claims` bound to the verified claim set. An evaluation error or missing claim makes that attribute **absent**; a missing `required_attributes` entry → `REJECTED/UNAUTHENTICATED`. All issuers map into one normalized attribute namespace, so rules are written once against `user.*` regardless of IdP.
- **Uses of attributes**: authz rules, dedup scope, quota keys, `TARGETED` group derivation, tenant resolution, audit log, opt-in trace/log attributes (`observability.trace_user_attributes`, `log_user_attributes`), forwarding to responders ([§25.8](25-auth.md)).
- User tokens are validated at admission (and at attach/cancel/get when supplied — they are optional there, [§17.4](17-cancellation-detach-attach.md)); expiry during a running call does not affect it.
- A user token that fails any check is refused `REJECTED/UNAUTHENTICATED` whose detail does not say which check failed [SD]; a node with no `auth.user` section trusts no issuer [SD] ([ADR 0263](../adr/0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md)). The key sets of the issuers are fetched in the background at start and refreshed every `jwks.refresh_interval` [SD].
- Responder Sessions never carry user tokens.

## 25.4 Control auth

```yaml
auth:
  control:
    issuers:                               # humans' IdP and CI OIDC providers
      - name: corp
        issuer: https://login.acme.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", email: "claims.email", groups: "claims.groups" }
      - name: github
        issuer: https://token.actions.githubusercontent.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", repository: "claims.repository", ref: "claims.ref" }
    roles:                                 # CEL bool over `control` attributes; admin ⊇ operator ⊇ viewer
      viewer:   "has(control.email)"
      operator: "'ostrel-operators' in control.groups"
      admin:    "'ostrel-admins' in control.groups"
    ui:
      issuer: corp                         # which issuer the UI logs in with
      client_id: ostrel-ui
      client_secret_env: OSTREL_UI_CLIENT_SECRET
      scopes: [openid, profile, email, groups]
      redirect_path: /ui/auth/callback
    cli:
      issuer: corp
      client_id: ostrel-cli                # public client; device authorization grant (RFC 8628) or loopback PKCE; optional `audience`
```

- **Admin API / MCP**: `Authorization: Bearer <JWT>` from any control issuer.
- **UI**: OIDC authorization code flow with PKCE; Ostrel is the relying party; the session is an encrypted, signed cookie (key from `control.session.cookie_key_env|file`, AES-256-GCM; `HttpOnly; Secure; SameSite=Lax`; TTL `session.ttl`). State-changing UI requests (htmx POSTs) require a CSRF token (double-submit) [SD]. The cookie is `__Host-ostrel_session` with `Path=/` ([ADR 0591](../adr/0591-the-session-cookie-is-host-ostrel-session-with-path-and-a-dev-node-s-is-a-plain-ostrel-session.md)), sealed under a key derived from the configured secret, and a login in progress is a sealed cookie of ten minutes no node keeps ([ADR 0592](../adr/0592-the-session-key-is-derived-from-the-configured-secret-and-a-login-in-progress-is-a-sealed-cookie-no-node-keeps.md)); a post needs an exact `Origin`, the token in `X-CSRF-Token` or the form, and a dev UI answers only its own host ([ADR 0593](../adr/0593-a-request-that-changes-state-of-the-ui-needs-an-exact-origin-and-a-token-of-its-session-and-a-dev-ui-answers-o.md)); the sign-in page names five causes ([ADR 0594](../adr/0594-the-sign-in-page-names-five-causes-and-echoes-none-and-a-person-with-no-role-is-told-so-on-a-page-of-its-own.md)); the ID token is verified for the client id and its nonce checked ([ADR 0595](../adr/0595-the-id-token-of-a-login-is-verified-for-the-client-id-of-the-login-and-its-nonce-is-checked-by-the-caller.md)) [SD].
- **CLI**: `ostrel ctl login` uses device authorization grant (or loopback PKCE if the IdP lacks it) and caches the token in `~/.config/ostrel/credentials.json` (0600); `OSTREL_TOKEN` env overrides (CI).
  - Decided once [SD] ([ADR 0416](../adr/0416-the-control-port-tells-anyone-the-issuer-and-the-client-id-the-cli-logs-in-with.md) to [0421](../adr/0421-no-token-and-no-device-code-leaves-the-cli-in-output-an-error-or-a-log.md)): the CLI learns the issuer and the client id from the unauthenticated `GET /api/v1/login` of the control port; where the issuer has no device authorization endpoint but names an authorization endpoint the login is the authorization code flow with PKCE on a loopback port ([ADR 0612](../adr/0612-ostrel-ctl-login-falls-back-to-the-authorization-code-flow-with-pkce-on-a-loopback-port-where-the-issuer-has-n.md)); `logout` revokes the refresh token at the issuer's `revocation_endpoint` and forgets the login whatever comes of it ([ADR 0613](../adr/0613-ostrel-ctl-logout-revokes-the-refresh-token-at-the-issuer-s-revocation-endpoint-and-forgets-the-login-whatever.md)); `auth.control.cli.audience` is sent as `audience` ([ADR 0614](../adr/0614-auth-control-cli-takes-an-audience-which-the-login-discovery-names-and-the-cli-sends-to-the-issuer.md)); the issuer and its endpoints must be https or on the machine; the cache is keyed by control plane URL (scheme and host in lower case, the default port and the trailing slash dropped), 0600 in a 0700 directory that is refused when others can enter it or another user owns it, written whole and refused when others can read it, and records the issuer that issued the login; an expired login (from 30 s before it expires) with a refresh token is refreshed once before a command and only by that issuer; `auth.control.cli.scopes` (default `[openid]`) are the scopes the device authorization asks for; before the code is shown the CLI says which server and which issuer; no token is ever printed [SD].
- **MCP**: OAuth 2.1 bearer tokens per the MCP authorization specification; Ostrel serves Protected Resource Metadata (RFC 9728) at `/.well-known/oauth-protected-resource` on the control port, listing the control issuers; unauthenticated requests get `401` with `WWW-Authenticate: Bearer resource_metadata="…"`.
- Role evaluation happens per request from the token's attributes (UI: from the ID token claims stored in the session).

## 25.5 Tenancy

Single backend; the tenant is an attribute resolved per call by `tenancy.tenant` (CEL string; environment: `client`, `user`). Default [SD]:

```cel
has(user.tenant) ? user.tenant : ("tenant" in client.labels ? client.labels["tenant"] : "")
```

The tenant (possibly `""`) is used in: default dedup scope, quota keys (`key: "tenant"`), `TARGETED` group derivation (`target: "'tenant-' + tenant"`), authz rules, audit, logs (`observability.logs.include_tenant`), KMS DEK scoping ([§27](27-payload-encryption.md)). Responders are not bound to tenants; tenant-pinned responders are achieved with `TARGETED` groups plus `authz.serve` rules on `group`.

## 25.6 CEL

### 25.6.1 Environments

| Context | Variables |
|---|---|
| attribute mapping, federation `client_id`/`condition` | `claims` (map) |
| `tenancy.tenant` | `client`, `user` |
| `authz.call`, `group_selection.target`, quota `key` | `client`, `user`, `tenant`, `request`, `op`, `now` |
| `idempotency.scope` (and the default scope) | `client`, `user`, `tenant`, `op` (identity only — no `request`, [§14.3](14-idempotency-dedup.md)) |
| `authz.serve` | `client`, `op`, `group`, `now` |
| `authz.cancel` | `call`, `caller`, `op`, `now` |
| control roles, registry ownership | `control`, `now` |

Types: `client` = `{id: string, labels: map(string,string)}`; `user` = `map(string, dyn)` of attributes (empty map when no user token); `tenant` = string; `request` = the request message, typed from the op's descriptor (field access by proto field name); `op` = `{id, package, service, method}`; `group` = string; `call` = `{id, op, tenant, scope, client_id, user_issuer, user_subject}`; `caller` = `{client: client, user: user, tenant, scope}` where `caller.scope` is computed with the target op's scope expression; `control` = `map(string, dyn)`; `now` = timestamp.

Functions: CEL standard library plus the `strings` extension (`split`, `lowerAscii`, `upperAscii`, `replace`, `trim`, `join`) and `matches` (RE2) [SD].

### 25.6.2 Limits

`auth.cel.max_expression_length`, `max_cost` (evaluation cost budget; exceeding → evaluation error), `eval_timeout`.

### 25.6.3 Errors

Runtime evaluation errors: in authz rules → treated as **deny** (`REJECTED/PERMISSION_DENIED`), logged at WARN with call_id and expression id; in scope/target/quota-key/tenant expressions → `REJECTED/INVALID_ARGUMENT` [SD]; in attribute mappings → attribute absent.

### 25.6.4 Compile-time checking

All expressions are compiled at config load (config expressions) or contract push (contract expressions). Type-checking requirements:
- references to `request.<path>` MUST resolve against the request message descriptor (field names, nested messages, repeated/map types); unknown fields are errors;
- references to unknown top-level variables are errors;
- functions must exist with matching arity.
If the chosen CEL library (e.g. `cel-interpreter`) lacks a full static type checker, Ostrel MUST implement an AST-walking reference checker for the rules above, and additionally evaluate each contract expression once against a synthesized default instance of the request (all fields default) and empty identities to surface type errors at push time (evaluation errors that stem only from absent map keys are tolerated).

## 25.7 Authorization rules

- `authz.call` — evaluated at admission ([§11.1](11-call-lifecycle.md) step 7). Absent → `auth.authz.default_call` (default `"false"`, i.e. deny). It is not re-evaluated for `GetCall`/`Attach`, which use the scope rule ([§17.4](17-cancellation-detach-attach.md)) [SD].
- `authz.serve` — evaluated per op at registration with `group`. Absent → `auth.authz.default_serve` (default deny).
- `authz.cancel` — evaluated for cancel requests. Absent → `auth.authz.default_cancel` (default: same creating client or same non-empty scope, [§17.2](17-cancellation-detach-attach.md)). Control-plane operators/admins bypass.
- `ostrel dev` uses `"true"` as the default for call/serve.

## 25.8 Identity forwarding to responders

A user's attributes reach a Responder each in its type, as a `map<string, AttributeValue>` of `string`, `bool`, `sint64` or a list of strings, so that an integer the issuer's mapping yields (a snowflake-style id up to 2^63 - 1) is delivered exactly and no call is refused for one [SD] ([ADR 0637](../adr/0637-a-users-attributes-reach-a-responder-typed-and-a-64-bit-integer-exactly.md)).

Each `Invocation` carries `client {id, labels}`, `user {id = subject, attributes}` (normalized attributes, not raw claims) and `tenant`. If the op sets `forward_token: true`, the raw on-behalf-of JWT is included in `forwarded_token`; it is stored in the call record encrypted when payload encryption is configured, and deleted when the call becomes terminal. Raw client tokens are never forwarded. The Backend keeps the token in a field of the call record of its own, never inside the encoded `forward` blob, hands it to the invocation of every claim of the call, and deletes it in the step that makes the call terminal, whichever the ending [SD] ([ADR 0267](../adr/0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md)).
