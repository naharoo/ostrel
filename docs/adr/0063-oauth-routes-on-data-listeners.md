# 0063. OAuth routes on data listeners

- Status: Accepted. Amended by [0580](0580-private-key-jwt-keys-are-an-inline-jwks-or-an-https-jwks-uri-and-exactly-one-of-them.md).
- Date: 2026-12-03

## Context

Listeners with `serve_oauth: true` (the default for `kind: grpc`) and the control port serve the client auth endpoints of spec [§25.2.1](../spec/25-auth.md):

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

The token endpoint limits requests by source address, starting from the peer's address. It reads the peer from axum's `ConnectInfo<SocketAddr>`, so the listener must be served with `into_make_service_with_connect_info::<SocketAddr>()`. A request without it is a 500, never a request without a source.

The routes take the current time from a `WallClock` (a plain `Fn() -> SystemTime`). Production passes `SystemTime::now`.

**What lives where.** `ostrel-auth` owns every rule:

- the rate limits and which keys they count;
- which address a request counts as coming from (`TrustedProxies::client_address`);
- the OAuth error codes, including the one for a limited request;
- the metadata document and the endpoint paths.

The edge owns only translation: form, `Authorization` and `X-Forwarded-For` parsing, and the mapping of results to HTTP status, headers and JSON. The control port can therefore reuse everything except that thin translation.

**Rate limiting.**

- **Algorithm.** GCRA, in memory and node-local. `RateLimit::new(per_second, burst)` gives an emission interval of one second divided by `per_second`, rounded down to whole nanoseconds. `TokenEndpointLimits::default()` is 20 req/s with a burst of 40.
- **One set per node.** A node holds one `TokenEndpointLimits`, shared by every listener and the control port.
- **Per source.** Every `POST /oauth2/token` is first counted against its source IP, before the request is read, so malformed requests count too. An IPv4-mapped IPv6 address counts as its IPv4 address. Other IPv6 addresses count per full address, not per /64, because the pods of one node may share a /64.
- **Source address behind proxies.** `trusted_proxies` is a listener setting for both kinds (`listeners[].trusted_proxies`); it moved out of the `http` block so gRPC listeners have it too. Entries are parsed into `Cidr` when the config is read; a malformed entry is a parse error. The source address is chosen as follows:
  - If the peer is not in `trusted_proxies`, the peer is the source, whatever it forwards. A client cannot spoof its address.
  - If it is, the source is the right-most `X-Forwarded-For` hop that is not a trusted proxy. Hops left of it may have been written by the client and are ignored. If every hop is trusted, the left-most is the source.
  - All `X-Forwarded-For` lines form one list, in order. Every hop must be a bare IP address. Anything else is malformed: `unknown`, a port, brackets, an empty hop, or a value that is not visible ASCII. A malformed header counts as absent, so the peer is the source.
  - IPv4-mapped IPv6 addresses are matched and counted as IPv4.
  - Only `X-Forwarded-For` is read. RFC 7239 `Forwarded` is not, because ingress controllers and load balancers set `X-Forwarded-For` universally, and reading two headers would let a client pick the one its proxy does not rewrite.
- **Linkerd.** The Linkerd proxy connects to the application from `127.0.0.1` and does not add `X-Forwarded-For` or `Forwarded` (linkerd2 issue 4219, still open). It passes any `X-Forwarded-For` the client sent through unchanged. It sets `l5d-client-id` to the mTLS identity of a meshed client, which is an identity, not an address. So under Linkerd:
  - Putting `127.0.0.1/32` in `trusted_proxies` lets any meshed client choose its own per-IP key. Do not do that unless something trustworthy in front rewrites `X-Forwarded-For`, such as an ingress whose inbound ports skip the proxy.
  - Without it, all callers through the local proxy share one per-IP limit per node. The per-`client_id` limit still applies per Client.
  - Limiting by `l5d-client-id` is not done. It would need its own trust rule, and the per-`client_id` limit already covers authenticated workloads.
- **Per `client_id`.** The `client_id` a well-formed request claims is counted before any credential is checked: the Basic one, the posted one, or the `client_id` parameter sent with an assertion. Guessing a secret therefore costs one request of that Client's limit. An assertion that claims no `client_id` is counted against the Client it maps to, once it is authenticated. A request rejected before it claims a Client, or an assertion refused before it maps to one, counts against no Client.
- **Refusals.** A refused request does not count.
- **Time.** A clock that goes back counts as no time elapsed: the limiter never uses a time earlier than the latest it has seen. If the next arrival time cannot be represented, the request is refused.
- **Memory.** Keys whose theoretical arrival has passed are forgotten. They would get a full burst anyway. The limiter prunes when it tracks 1024 keys, and afterwards whenever the number of tracked keys doubles, so memory stays bounded by the keys active within the last burst window.
- **Other routes.** The metadata and JWKS routes are not limited.
- **Limited response.** `429 Too Many Requests` with `{"error":"temporarily_unavailable"}` and `Retry-After` in whole seconds, rounded up. RFC 6749 [§5.2](../spec/05-binary-subcommands.md) defines no code for this case, so the authorization endpoint's code for an overloaded server is used, and the HTTP status says the rest.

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
  - A parameter sent twice is `invalid_request` (RFC 6749 [§3.2](../spec/03-architecture.md)), even when both values are empty.
  - A parameter without a value counts as omitted (RFC 6749 [§3.1](../spec/03-architecture.md)).
  - Unknown parameters are ignored.
- **`Authorization` header.**
  - The scheme must be `Basic`, in any letter case.
  - The credentials are standard base64, split at the first `:`, and each part is form-decoded (RFC 6749 [§2.3.1](../spec/02-glossary.md)).
  - Another scheme, an undecodable header, or a missing `:` is `invalid_client`, because client authentication failed.

**Metadata.**

- **`jwks_uri`.** It is the issuer, without a trailing `/`, followed by `/.well-known/jwks.json`. The default token endpoint is built the same way.
- **`token_endpoint_auth_methods_supported`.** It lists `private_key_jwt`, as the spec requires, although `private_key_jwt` Clients cannot be loaded until M5. Federated client assertions use the same request form.
- **`token_endpoint_auth_signing_alg_values_supported`.** It is the default accepted set (RS256, PS256, ES256, EdDSA), which every federation entry uses.

## Consequences

- The composition root builds one `OAuthRoutes` for each listener with `serve_oauth`. All of them share one `Arc<ClientAuth>` and one `Arc<TokenEndpointLimits>`. Each gets the `TrustedProxies` of its listener's `trusted_proxies`, and the router is served with connect info. The gRPC service (M1-30, M1-31) is merged into the same router.
- `ostrel-control` must serve the same routes on the control port, and it may not depend on `ostrel-edge-grpc`. The HTTP translation (form and header parsing, the response mapping) must either move to a crate both driving adapters may depend on, or be re-implemented thinly there. This is decided in M1-33; the rules in `ostrel-auth` are already shared.
- The token endpoint path has one home, `ostrel_config::TOKEN_ENDPOINT_PATH`, which `ostrel-auth` re-exports.
- The HTTP listener (M1-30 onwards) reads `listeners[].trusted_proxies` for audit and logs through the same `TrustedProxies`.
- Rate-limit state is lost on restart and is not shared between nodes. The spec accepts this by saying "node-local".
