# 1401. An ownership rule alone authorizes checking and pushing contracts under its prefix

- Status: Accepted. Amends [0363](0363-every-route-of-the-admin-api-declares-its-role-through-one-gate.md): the two contract routes declare "any authenticated principal" instead of the viewer role
- Date: 2026-12-24

## Context

[§29.1](../spec/29-control-plane.md) said `contracts:check` needs viewer and ownership, and `contracts:push` ownership alone; the code gated both behind the viewer role, with `registry.ownership` checked on top. A CI identity configured as the spec reads for push, a control issuer and a matching ownership rule with no `auth.control.roles` entry, was refused 403 at both.

The viewer role opens the whole read surface of the Admin API. Requiring it of a CI identity that only checks and pushes adds breadth to its grant and no safety: the ownership rule is already an explicit, narrow, per-prefix grant, and the push pipeline's ownership step (the `allow` of the longest matching prefix; no matching prefix leaves the package to admins; `force` is admin only) decides every check and push.

## Decision

An explicit `registry.ownership` rule is itself the authorization to check and push the contracts under its prefix. `POST /api/v1/contracts:check` and `POST /api/v1/contracts:push` declare the access "authenticated": any principal whose bearer token verifies reaches the ownership step, with or without a role, and that step is the only decider, unchanged.

- Every route still declares its access through the one gate. The gate knows two levels: a role, and authenticated. Every other route keeps the role it declared, and a token that grants no role is refused on them with 403, `urn:ostrel:control:forbidden` and a `control.denied` record, as before.
- An unauthenticated caller is refused 401 as before. A caller refused by the ownership step is answered 403 with the ownership error code (`NOT_OWNER`, `ADMIN_ONLY`, `FORCE_REQUIRES_ADMIN`) and audited as an ownership denial, whatever its role.
- `ControlPrincipal.role` is optional. `ControlAuth::authenticate` makes a principal of a valid token that matches no role; `principal_of`, which signs a UI session in, still refuses it with `NoRole`, and the MCP endpoint refuses it 403 as before, so the UI and the MCP tools are unchanged: both need a role.
- A principal with no role is not an admin: it never forces a push and never pushes under a prefix no rule owns.

The pipeline runs parse, then ownership, then link. Before a grant, a principal with a verified token reaches only authentication, the reading of the body and the decoding of the descriptor set; ownership refuses it (`ADMIN_ONLY`, `NOT_OWNER`, `FORCE_REQUIRES_ADMIN`) before the set is linked, so it never drives the linker and receives no link error. With no `registry.ownership` rule that matches, such a principal is refused exactly as a viewer is.

## Consequences

- A CI identity needs an ownership rule and no `auth.control.roles` entry; roles remain for the read, operate and admin surfaces. The skills and the guides say so.
- An identity that holds a role keeps its outcome: the ownership step decided for viewers and operators before, and decides the same now.
- `ostrel ctl` flows that pass through a viewer-gated route would still need the role; the contract check and push flows do not (they call only the two contract routes).

## Alternatives considered

- Keep viewer and correct the spec: forces the whole read surface on every CI identity for no gain in safety.
- A narrower role between none and viewer: a new concept for the same ownership decision, and a second grant to keep in step with the ownership rule.
