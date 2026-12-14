# 0295. CORS never allows credentials, exposes the `Ostrel-*` response headers and answers a preflight before authentication

- Status: Accepted
- Date: 2026-12-13

## Context

[§24.9](../spec/24-edge-http.md) says only that a listener may set `http.cors: {allowed_origins, max_age}`. It does not say whether credentials are covered, which response headers a browser may read, which request headers a preflight allows, or where in the request the preflight is answered. A browser reads no response header outside the CORS-safelisted set unless it is exposed, and `Location` is not safelisted, so the 202 flow of [§24.3](../spec/24-edge-http.md) fails in a browser without it. A browser never sends `Authorization` on a preflight.

## Decision

1. **`Access-Control-Allow-Credentials` is never sent, and no config key enables it.** The data plane has no cookies; a user token in `Authorization` needs only `Access-Control-Allow-Headers`. A literal `*` origin is therefore safe.
2. **`Access-Control-Expose-Headers`** lists `Ostrel-Call-Id`, `Ostrel-Outcome`, `Ostrel-Attempts`, `Location`, `Retry-After`, `RateLimit`, `RateLimit-Policy`, `Deprecation` and `Preference-Applied`.
3. **`Access-Control-Allow-Headers`** echoes `Access-Control-Request-Headers` filtered against the fixed request headers of §24.2 plus the headers that `metadata.allowed_prefixes` allows, because CORS has no prefix wildcard.
4. **A preflight `OPTIONS` is answered before authentication.**
5. Every response of a listener with CORS configured carries `Vary: Origin`.

## Consequences

A browser client with a user token alone can call an op across origins (acceptance clause 5). A cross-site page cannot use ambient credentials. Two failures stay invisible to a test that is not a browser, so the acceptance scenario issues a real `OPTIONS`.
