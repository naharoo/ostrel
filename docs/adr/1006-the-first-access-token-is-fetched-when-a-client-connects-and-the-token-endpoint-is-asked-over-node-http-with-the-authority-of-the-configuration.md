# 1006. The first access token is fetched when a client connects, and the token endpoint is asked over node http with the authority of the configuration

- Status: Accepted
- Date: 2026-12-19

## Context

A credential the token endpoint refuses is otherwise found on the first call, after a call id was made and while the caller expects a call outcome. The runtime must reach the token endpoint without a dependency of its own.

## Decision

`connect(settings, surroundings)` resolves the configuration (settings over the environment), checks the bounds, reads the certificate authority file, builds the pool, the token holder and the gateway, and fetches the first token before it answers: a refusal or an unreachable endpoint is a `TokenError` thrown from `connect`, with nothing sent to a node. The token endpoint is asked with `node:http` or `node:https` (the authority of the configuration, else the system roots), each request bounded by the `tokenRequest` wait of ten seconds, so an endpoint that never answers ends as unreachable. A token is renewed at two thirds of its lifetime and an endpoint that names no lifetime is refused, since the runtime could not renew it. A TLS connection to a node offers ALPN `h2` and is refused where the peer does not select it; a certificate the authority does not vouch for ends the call `UNAVAILABLE` and not executed, with nothing sent.

A test replaces the environment, the time and the token source through `Surroundings`; the defaults reach the process and the network and are tested against a local endpoint.

## Consequences

`connect` is the one way to build a client from configuration. The default path adds no runtime dependency beyond `@bufbuild/protobuf`.
