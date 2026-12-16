# 0434. The issuer's configuration must name the issuer asked for, and a refused configuration is an error

- Status: Accepted. Amends [0417](0417-ostrel-ctl-login-is-the-device-authorization-grant-against-an-issuer-that-is-https-or-this-machine.md)
- Date: 2026-12-15

## Context

[ADR 0417](0417-ostrel-ctl-login-is-the-device-authorization-grant-against-an-issuer-that-is-https-or-this-machine.md) read the endpoints out of `{issuer}/.well-known/openid-configuration` without checking whose document it was, and read a `404` JSON body as "the issuer offers no device grant". OpenID Connect Discovery 1.0 and RFC 8414 say the `issuer` of the document MUST be identical to the URL it was fetched for, so that a document cannot be served for another issuer (the mix-up attack).

## Decision

- The document's `issuer` is compared with the issuer the control plane named, **exactly**, as a string: a trailing slash is another name. A difference ends with `the issuer at `<asked>` names another issuer in its configuration, `<named>`: nothing is sent to it`; a document with no `issuer` ends with `the issuer's configuration answer has no `issuer``. This runs before any request to an endpoint the document names, on a login and on a refresh.
- A configuration answer that is not 2xx ends with `the issuer at `<url>` answered <status> to the request for its configuration`; it is never read as a document.

## Consequences

An issuer that publishes its document with another spelling of its name (a trailing slash) cannot be used until it is fixed or the control plane names it as it spells itself; the error shows both names.

## Alternatives considered

- Accepting one trailing slash of difference: refused, the specifications allow none.
