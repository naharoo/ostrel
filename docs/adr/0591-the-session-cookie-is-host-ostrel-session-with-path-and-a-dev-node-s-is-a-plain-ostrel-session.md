# 0591. The session cookie is `__Host-ostrel_session` with `Path=/`, and a dev node's is a plain `ostrel_session`

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 17 of the milestone says the session cookie is `HttpOnly; Secure; SameSite=Lax; Path=/ui/` with the `__Host-` prefix. A browser accepts the prefix only on a cookie with `Secure` and `Path=/`: a `__Host-` cookie with another path is dropped, so the two requirements cannot both hold. `ostrel dev` is served over plain http on loopback, where a `Secure` cookie is not reliably kept.

## Decision

The session cookie is `__Host-ostrel_session=<value>; Path=/; Max-Age=<control.session.ttl>; HttpOnly; Secure; SameSite=Lax` where `control.public_url` is https, and the cookie of a login in progress is `__Host-ostrel_login` likewise with `Max-Age=600`. The prefix is kept, since it is what stops a sibling host from planting a cookie, and `Path=/` is the price. The cookie therefore reaches `/api/v1/` and `/mcp` too, which read no cookie: they take a bearer token only. Where `control.public_url` is http (a loopback address) and on a dev node, the names are `ostrel_session` and `ostrel_login` and `Secure` is left off. Ending a cookie is the same cookie with `Max-Age=0`.

## Consequences

A browser keeps the cookie; a cookie planted from a sibling host cannot replace it. The cookie travels on requests to the Admin API, where it is ignored. A config that puts the control port under plain http on a non-loopback address is a config error `config check` will refuse in the change that serves the UI.

## Amendment (round F1)

`config check` and the node refuse a plain-http `control.public_url` whose host is not this machine where the UI serves sign-in (`PlainHttpOffThisMachine`), as this ADR meant; a callback `auth.control.ui.redirect_path` that a page, an action or an asset of the UI serves, or that holds `{`, `}` or `*`, is refused as well (`UnservableRedirectPath`), since a clash would panic the router. A session is valid only for the issuer `auth.control.ui` names now: a session whose issuer is another is treated as no session and its cookie is cleared. A person who holds no role can still sign out, with the same origin and token check as anyone.
