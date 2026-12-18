# 0611. A node serves MCP where control.mcp.enabled is true, which is its default, and names the resource metadata in every 401 of the control port

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 23 keeps `control.mcp.enabled` at its `[SD]` default, true, and has the protected resource metadata (RFC 9728) served and named by every 401 of the control port once MCP is enabled; `control.mcp` was an inert section (M7a) until a node read it.

## Decision

The node mounts the endpoint while `control.mcp.enabled` holds and `cancel_call` is offered where `allow_writes` holds. `/.well-known/oauth-protected-resource` (and the same under `/mcp`) answers, with no token, `{resource, authorization_servers, bearer_methods_supported}`: the resource is `control.public_url` without a trailing slash and `/mcp`, or, where the file names none, the address the control port bound (an unspecified one named `127.0.0.1`); the authorization servers are the `issuer` URLs of `auth.control.issuers`. The `Host` the endpoint answers to is the public URL's authority and the loopback names of the bound port, and any where there is no public URL; a dev node answers to its loopback names alone. The whole control router is wrapped so that a 401 whose `WWW-Authenticate` is the bare `Bearer` becomes `Bearer resource_metadata="<base>/.well-known/oauth-protected-resource"`; a 401 that already says more is left. `control.mcp` leaves the inert sections, which are now none.

## Consequences

MCP is served by default, as the spec's default says; its tools are read-only and every one needs a token the control port accepts. A node with no `control.public_url` names its bound address in the metadata, which is wrong behind a proxy: `config check` is the place to say so, in the stage that owns the defaults.

## Amendment (round F1)

Where `control.public_url` is not set the node names no resource: it serves no `/.well-known/oauth-protected-resource` (404) and a 401 names no `resource_metadata`, since the address the port bound is not one a client elsewhere can reach and the metadata would point a client at itself. The node logs a warning at startup, as `ostrel config check` warns.
