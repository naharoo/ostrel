# 0593. A request that changes state of the UI needs an exact origin and a token of its session, and a dev UI answers only its own host

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 18 asks for a double-submit token bound to the session and an `Origin` check against `control.public_url`. It does not say what a missing `Origin` is, where the token travels, or how a UI with no login and no `control.public_url` (`ostrel dev`) is kept from a page of another site.

## Decision

A request whose method is not GET, HEAD or OPTIONS is carried out only when its `Origin` header is present and equals one of the origins the UI serves (the scheme, host and port of `control.public_url`; for a dev node the loopback origins of its bound address), and when it carries the CSRF token of its session in the `X-CSRF-Token` header (htmx sends it from the `hx-headers` of every page) or in the form field `csrf_token`. The token is the HMAC of the session's CSRF secret, compared in constant time; a token of another session, a changed one and an empty one are refused. Any refusal is a 403 page, audited `control.denied` with the surface `ui`, the subject and the reason, and changes nothing. A dev node also answers only the `Host` values of its own address (421 otherwise), so that a page of another site that reaches a login-less admin UI by DNS rebinding finds nothing.

## Consequences

A browser that sends no `Origin` on a post is refused; every current browser sends one. A reverse proxy must pass `Origin` through unchanged.
