# The web UI, its login and MCP

Every node serves two ways to look at a cluster besides the Admin API and `ostrel ctl`: a web UI at `/ui/` and an MCP endpoint at `/mcp`, both on the control port. Both are the Admin API with a different face: they read what it reads, ask the same role of the person, and write the same audit events. For the normative word see the [control plane](../spec/29-control-plane.md) and [authentication](../spec/25-auth.md).

## What the UI shows

| Page | What it is for |
|---|---|
| Overview | Calls in flight, queue depth, free credits and registrations, what needs attention, and the nodes. |
| Calls, and one call | Filter and page the calls; a call's state, attempts, outcome and payloads. A Broadcast call shows one branch per group with its own outcome; a streaming call shows each channel's last sequence and grant. |
| Ops, and one op | Every op with whether calls may use it; an op's effective policy, with the layer each value comes from (builtin, cluster, service, op, group override), its groups and its registrations. |
| Registrations | Who serves what, per group and per Responder, and a way to remove a registration. |
| Contracts | The latest revision of each contract, its revisions, a diff of two, the `.proto` rendered from the stored descriptor, and a check of a descriptor set that changes nothing. |
| Dedup, Clients, Nodes, Config, Audit | A dedup record by key, the clients, the nodes and their listeners, the effective config with its hash, and the audit log. |

A person sees what their role allows: a **viewer** reads, an **operator** also cancels calls and removes registrations, an **admin** also reveals payloads, reads the config and the audit log and deletes contracts. A payload is revealed only for an op marked inspectable, only to an admin, and every reveal is audited. A finished Broadcast and a stream never offer a reveal.

## Turning it on

The UI is on by default (`control.ui.enabled` is `true`). A node that asks a token of its control port and serves the UI needs three more keys, and `ostrel config check` refuses a config that lacks one:

- `control.public_url`: the address people reach the control port at, which the issuer redirects back to.
- `control.session.cookie_key_env` (or `cookie_key_file`): the key that seals the session cookie. All nodes of a cluster share it, so a person stays signed in across nodes.
- `auth.control.ui`: the issuer, the client id and the client secret (`client_secret_env`) Ostrel signs people in with.

A node that has no use for the UI sets `control.ui.enabled: false` and needs none of the three. [Appendix B](../spec/b-example-config.md) has the three set.

## Signing in

Open `/ui/`. The sign-in page offers one button: sign in with the issuer named by `auth.control.ui.issuer`. Ostrel is the relying party of an OIDC authorization code flow with PKCE, so the issuer's password never reaches Ostrel. The roles come from the claims, by the CEL expressions of `auth.control.roles`; a person who matches none is told so and gets no session. The session is a sealed cookie that lives `control.session.ttl` (8 h by default); signing out ends it, and every state-changing request carries a token the page holds.

A dev node (`ostrel dev`) has no login: it reads the person from the token without checking it and serves the UI to loopback only.

## The CLI's login

`ostrel ctl login` reads the issuer and client id from the control port (`auth.control.cli`), runs the device authorization grant, or the authorization code flow with PKCE through a loopback address where the issuer has no device grant, and caches the login. `ostrel ctl logout` revokes it at the issuer where the issuer allows and forgets it. `OSTREL_TOKEN` overrides the cache in CI.

## MCP

`control.mcp.enabled` (default `true`) serves MCP over Streamable HTTP at `/mcp`. A client signs in as a person does, with a token of an `auth.control` issuer; a 401 names the protected resource metadata at `/.well-known/oauth-protected-resource`, which tells a client where to sign in. That metadata names `control.public_url`, so `ostrel config check` warns where MCP is on and `control.public_url` is not set.

The tools are the Admin API's reads: `list_contracts`, `get_contract`, `diff_revisions`, `check_contract`, `list_ops`, `get_op_policy`, `list_registrations`, `list_calls`, `get_call`, `get_dedup_record`, `list_nodes`, and for an admin `get_config` and `list_audit`. A client is offered only the tools its role holds. `cancel_call` exists only where `control.mcp.allow_writes` is `true` and then only for an operator. A payload and a contract push are never offered through MCP. Every call of a tool is audited with the surface `mcp`.
