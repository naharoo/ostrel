# 0063. OAuth routes on data listeners

- Status: Proposed
- Date: 2026-12-03

## Context

Listeners with `serve_oauth: true` (the default for `kind: grpc`) and the control port serve the client auth endpoints of spec §25.2.1:

- `POST /oauth2/token`;
- the RFC 8414 metadata at `/.well-known/oauth-authorization-server` and, as the same document, at `/.well-known/openid-configuration`;
- the JWKS at `/.well-known/jwks.json`.

Token issuance, validation and the request rules already live in `ostrel-auth` ([ADR 0051](0051-client-auth-tokens-and-keys.md)).

The spec fixes the paths, the metadata members and the RFC 6749 error codes. It also says the endpoint is rate limited per `client_id` and per source IP, node-locally, at 20 req/s with a burst of 40 [SD]. It is silent on several points:

- the HTTP stack;
- where the rate-limiting rules live, how the limits count, and what a limited request receives;
- the `jwks_uri`;
- how the form and the `Authorization` header are parsed;
- which errors carry a description.

Adapters hold no business rules ([ADR 0023](0023-clean-architecture-crate-dependency-rule.md)). `ostrel-auth` may not use HTTP frameworks, and it reads no clock.

## Decision

**HTTP stack.** `ostrel-edge-grpc` builds the routes as an `axum` 0.8.9 `Router` (MIT). It uses only the `json` and `tokio` features. axum is already in the tree through tonic, and tonic 0.14 converts between its `Routes` and an `axum::Router`, so the gateway service and these routes can share one port.

The token endpoint limits requests by the peer's address. It reads that address from axum's `ConnectInfo<SocketAddr>`, so the listener must be served with `into_make_service_with_connect_info::<SocketAddr>()`. A request without it is a 500, never a request without a source.

The routes take the current time from a `WallClock` (a plain `Fn() -> SystemTime`). Production passes `SystemTime::now`.

**What lives where.** `ostrel-auth` owns every rule:

- the rate limits and which keys they count;
- the OAuth error codes, including the one for a limited request;
- the metadata document and the endpoint paths.

The edge owns only translation: form and header parsing into `TokenRequest`, and the mapping of results to HTTP status, headers and JSON. The control port can therefore reuse everything except that thin translation.

**Rate limiting.**

- **Algorithm.** GCRA, in memory and node-local. `RateLimit::new(per_second, burst)` gives an emission interval of one second divided by `per_second`, rounded down to whole nanoseconds. `TokenEndpointLimits::default()` is 20 req/s with a burst of 40.
- **One set per node.** A node holds one `TokenEndpointLimits`, shared by every listener and the control port.
- **Per source.** Every `POST /oauth2/token` is first counted against its source IP, before the request is read, so malformed requests count too. An IPv4-mapped IPv6 address counts as its IPv4 address. Other IPv6 addresses count per full address, not per /64, because the pods of one node may share a /64.
- **Per `client_id`.** The `client_id` a well-formed request claims is counted before any credential is checked: the Basic one, the posted one, or the `client_id` parameter sent with an assertion. Guessing a secret therefore costs one request of that Client's limit. An assertion that claims no `client_id` is counted against the Client it maps to, once it is authenticated. A request rejected before it claims a Client, or an assertion refused before it maps to one, counts against no Client.
- **Refusals.** A refused request does not count.
- **Time.** A clock that goes back counts as no time elapsed: the limiter never uses a time earlier than the latest it has seen. If the next arrival time cannot be represented, the request is refused.
- **Memory.** Keys whose theoretical arrival has passed are forgotten. They would get a full burst anyway. The limiter prunes when it tracks 1024 keys, and afterwards whenever the number of tracked keys doubles, so memory stays bounded by the keys active within the last burst window.
- **Other routes.** The metadata and JWKS routes are not limited.
- **Limited response.** `429 Too Many Requests` with `{"error":"temporarily_unavailable"}` and `Retry-After` in whole seconds, rounded up. RFC 6749 §5.2 defines no code for this case, so the authorization endpoint's code for an overloaded server is used, and the HTTP status says the rest.

**Responses.**

- **Statuses.** `invalid_client` is 401, `server_error` 500 and `temporarily_unavailable` 429. Every other error is 400.
- **Challenge.** Every 401 carries `WWW-Authenticate: Basic realm="ostrel"`, because RFC 7235 requires a challenge.
- **Caching.** Every token endpoint response carries `Cache-Control: no-store` and `Pragma: no-cache`.
- **Success.** The body is `{"access_token", "token_type": "Bearer", "expires_in"}`, with `expires_in` in seconds.
- **Descriptions.** Only malformed requests get an `error_description`: the `TokenRequestError` and the form errors. A refused credential, a refused assertion, a disabled Client and Ostrel's own failures get none, so the endpoint does not tell an unknown Client from a wrong secret.
- **Content type.** The metadata and the JWKS are served as `application/json`.

**Parsing.**

- **Body.** `Content-Type` must be `application/x-www-form-urlencoded`. Media-type parameters are allowed and letter case is ignored. Any other type is `invalid_request`. The body is limited to 64 KiB; a larger or unreadable body is `invalid_request`.
- **Parameters.**
  - Names and values are form-decoded: `+` becomes a space, then percent-decoding.
  - A result that is not UTF-8 is `invalid_request`.
  - A parameter sent twice is `invalid_request` (RFC 6749 §3.2), even when both values are empty.
  - A parameter without a value counts as omitted (RFC 6749 §3.1).
  - Unknown parameters are ignored.
- **`Authorization` header.**
  - The scheme must be `Basic`, in any letter case.
  - The credentials are standard base64, split at the first `:`, and each part is form-decoded (RFC 6749 §2.3.1).
  - Another scheme, an undecodable header, or a missing `:` is `invalid_client`, because client authentication failed.

**Metadata.**

- **`jwks_uri`.** It is the issuer, without a trailing `/`, followed by `/.well-known/jwks.json`. The default token endpoint is built the same way.
- **`token_endpoint_auth_methods_supported`.** It lists `private_key_jwt`, as the spec requires, although `private_key_jwt` Clients cannot be loaded until M5. Federated client assertions use the same request form.
- **`token_endpoint_auth_signing_alg_values_supported`.** It is the default accepted set (RS256, PS256, ES256, EdDSA), which every federation entry uses.

## Consequences

- The composition root builds one `OAuthRoutes` for each listener with `serve_oauth`, sharing one `Arc<ClientAuth>` and one `Arc<TokenEndpointLimits>`, and serves the router with connect info. The gRPC service (M1-30, M1-31) is merged into the same router.
- The control port will need the same thin translation. When it serves these routes, the translation either moves to a place both driving adapters may use, or is shared through `ostrel-auth` types.
- `ostrel-config` builds the default token endpoint with its own `/oauth2/token` literal. It agrees with `TOKEN_ENDPOINT_PATH`, but it is a second spelling until the config can use the constant.
- Behind a proxy that connects from a fixed address, every caller shares one per-source limit. §25.2.1 does not say which address counts as the source when a mesh proxy terminates the connection, and gRPC listeners have no `trusted_proxies`. This is open for the maintainer.
- Rate-limit state is lost on restart and is not shared between nodes. The spec accepts this by saying "node-local".
