# 0363. Every route of the Admin API declares its role through one gate

- Status: Accepted. Amended by [1401](1401-an-ownership-rule-alone-authorizes-checking-and-pushing-contracts-under-its-prefix.md)
- Date: 2026-12-14

## Context

Roles had no order and no per-endpoint check: [§29.3](../spec/29-control-plane.md) says an operator may do what a viewer may, and an admin what an operator may, and each route of [§29.1](../spec/29-control-plane.md) names the role it needs. A route that checked its own role would forget to, one day.

## Decision

`ControlRole` is ordered viewer < operator < admin, and `ControlRole::holds(required)` says whether a role covers another. Every route of the Admin API is registered through `gated(verb, role, handler)`, which authenticates the request, refuses it when the principal's role does not hold the route's, and only then calls the handler with the caller. A refusal is a 403 problem+json that names the required role and the one the token grants, and a `control.denied` audit record whose detail names the method, the path and both roles. A token that grants no role is refused as before. The contract check and push are viewer routes, their ownership rules unchanged.

## Consequences

A route cannot be added without naming its role. The gate runs before the body of a request is read, so an upload from a principal that may not make it is never read. The 403 names roles to a caller that already authenticated, which the 401 for a token that does not verify must never do.
