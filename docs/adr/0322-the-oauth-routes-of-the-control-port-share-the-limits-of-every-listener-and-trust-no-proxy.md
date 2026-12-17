# 0322. The OAuth routes of the control port share the limits of every listener and trust no proxy

- Status: Accepted. Amended by [0596](0596-control-trusted-proxies-names-the-proxies-whose-x-forwarded-for-the-control-port-believes.md)
- Date: 2026-12-14

## Context

[§25.2.1](../spec/25-auth.md) says the OAuth endpoints are served on listeners with `serve_oauth` and on the
control port; no milestone built them on the control port, and the control port has no connection limit, so
a source can reach its token endpoint as often as it likes. An `http` listener serves OAuth only when it sets
`serve_oauth: true`, because the spec gives that default to the `grpc` kind alone.

## Decision

1. The OAuth routes of every port are built from the one `Arc<TokenEndpointLimits>` the node's client auth holds:
   what a source spends against the token endpoint on one port is spent on all of them. A second set per port would
   double what a source may spend.
2. The control port trusts no proxy: it has no `trusted_proxies` key, so the peer address is the source and
   `X-Forwarded-For` is not read.
3. The routes read token time from the node's `Clock`, and decide their limits on its monotonic reading, as the
   routes of the listeners do. The edge of an `http` listener reads token time from that same clock, which the
   admission reads too, so a token has one time.
4. The built-in config of `ostrel dev` has an `http` listener on 7710 that sets `serve_oauth: true`.

## Consequences

An operator behind a proxy that serves the control port sees one address for every client there, and the per-IP
limit of the token endpoint is spent by all of them together; a `trusted_proxies` key for the control port may be
added when an operator needs it. A client that spends its budget on a listener finds it spent on the control port.
