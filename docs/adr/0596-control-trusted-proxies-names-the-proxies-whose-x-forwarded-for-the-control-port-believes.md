# 0596. `control.trusted_proxies` names the proxies whose `X-Forwarded-For` the control port believes

- Status: Accepted. Amends [0322](0322-the-oauth-routes-of-the-control-port-share-the-limits-of-every-listener-and-trust-no-proxy.md)
- Date: 2026-12-17

## Context

[ADR 0322](0322-the-oauth-routes-of-the-control-port-share-the-limits-of-every-listener-and-trust-no-proxy.md) has the control port trust no `X-Forwarded-For`. A control port behind a load balancer then sees every request from the balancer: the audit record's `ip`, the refusal log, the token endpoint's per-source limit and the UI's login throttling all name the balancer.

## Decision

A key `control.trusted_proxies: [cidr]`, empty by default, which keeps ADR 0322's behaviour. A request whose peer is in the list is from the right-most `X-Forwarded-For` hop that is not in the list; a header that is not a list of addresses counts as absent; the hops left of that one are never believed. The source so found is the `ip` of the audit record, of the refusal log and of the limit on refused credentials, and the source the token endpoint of the control port limits by.

## Consequences

Behind a proxy that is not listed, every request is the proxy. An operator who lists a proxy that does not overwrite the header lets a client choose its source.

## Amendment (round F1)

The walk reads a hop only after the hop to its right proved to be a trusted proxy, so what a client wrote to the left of the first untrusted hop is never parsed, and junk there no longer voids the header. A hop a trusted proxy wrote that is not an address still voids it, and the peer is the source.
