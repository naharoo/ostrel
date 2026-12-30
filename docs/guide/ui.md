# The web UI, its login and MCP

Every node serves two ways to look at a cluster besides the Admin API and `ostrel ctl`: a web UI at `/ui/` and an MCP endpoint at `/mcp`, both on the control port. Both are the Admin API with a different face: they read what it reads, ask the same role of the person, and write the same audit events. For the normative word see the [control plane](../spec/29-control-plane.md) and [authentication](../spec/25-auth.md).

## What the UI shows

| Page | What it is for |
|---|---|
| Overview | Calls in flight, queue depth, free credits and registrations, what needs attention, and the nodes. A read that fails is shown as unread, with the reason, never as zero or as an empty list; every other panel keeps its data and the page recovers at its next poll. An unreachable shard is named under Needs attention. |
| Calls, and one call | Filter and page the calls (while a shard of a sharded Backend does not answer the list shows the calls of the others and says "This list is incomplete: shard 1 did not answer."; cancelling matching calls needs every shard and says so); a call's state, attempts, outcome and payloads. A Broadcast call shows one branch per group with its own outcome; a streaming call shows each channel's last sequence and grant. |
| Ops, and one op | Every op with whether calls may use it; an op's effective policy, with the layer each value comes from (builtin, cluster, service, op, group override), its groups and its registrations. |
| Registrations | Who serves what, per group and per Responder, and a way to remove a registration. |
| Contracts | The latest revision of each contract, its revisions, a diff of two, the `.proto` rendered from the stored descriptor, and a check of a descriptor set that changes nothing. |
| Dedup, Clients, Nodes, Config, Audit | A dedup record by key, the clients, the nodes with their listeners and, for a sharded Backend, a Shards panel (each shard's endpoint, slots and health as this node last probed it, and which is the home shard), the effective config with its hash, and the audit log. |

A person sees what their role allows: a **viewer** reads, an **operator** also cancels calls and removes registrations, an **admin** also reveals payloads, reads the config and the audit log and deletes contracts. A payload is revealed only for an op marked inspectable, only to an admin, and every reveal is audited. A finished Broadcast and a stream never offer a reveal.

## Turning it on

The UI is on by default (`control.ui.enabled` is `true`). A node that asks a token of its control port and serves the UI needs three more keys, and `ostrel config check` refuses a config that lacks one:

- `control.public_url`: the address people reach the control port at, which the issuer redirects back to.
- `control.session.cookie_key_env` (or `cookie_key_file`): the key that seals the session cookie. All nodes of a cluster share it, so a person stays signed in across nodes.
- `auth.control.ui`: the issuer, the client id and the client secret (`client_secret_env`) Ostrel signs people in with.

`control.public_url` must be https unless its host is this machine (`localhost` or a loopback address): the session cookie is `Secure` and `__Host-` prefixed only over https, so `config check` refuses plain http elsewhere. `auth.control.ui.redirect_path` (default `/ui/auth/callback`) must be a path under `/ui/` that no page serves.

A node that has no use for the UI sets `control.ui.enabled: false` and needs none of the three.

**Upgrading.** A node that has `auth.control` configured and says nothing about the UI now serves it, and so refuses to start (and `config check` refuses its file) until the three keys are set or `control.ui.enabled: false` is. Do this before rolling the new version. [Appendix B](../spec/b-example-config.md) has the three set.

## Signing in

Open `/ui/`. The sign-in page offers one button: sign in with the issuer named by `auth.control.ui.issuer`. Ostrel is the relying party of an OIDC authorization code flow with PKCE, so the issuer's password never reaches Ostrel. The roles come from the claims, by the CEL expressions of `auth.control.roles`; a person who matches none is told so and gets no session. The session is a sealed cookie that lives `control.session.ttl` (8 h by default), and every state-changing request carries a token the page holds. Signing out clears the cookie in that browser and nothing else: the cookie is self-contained and no node keeps a list of sessions, so a copy of it stays valid until it expires. To end every session at once, change the cookie key (`control.session.cookie_key_env` or `cookie_key_file`) on all nodes. A session is also valid only for the issuer `auth.control.ui.issuer` names now: if the config changes that issuer, the sessions of the old one end at their next request. A person whose role was removed is told so at their next request, and can still sign out.

The roles are read from the stored claims on every request, so a change of `auth.control.roles` reaches a signed-in person at once.

A dev node (`ostrel dev`) has no login: it reads the person from the token without checking it and serves the UI to loopback only, unless `ostrel dev --control-bind HOST:PORT` puts the control port elsewhere, which its banner says.

## The CLI's login

`ostrel ctl login` reads the issuer and client id from the control port (`auth.control.cli`), runs the device authorization grant, or the authorization code flow with PKCE through a loopback address where the issuer has no device grant, and caches the login. `ostrel ctl logout` revokes its refresh token at the issuer and forgets the login on this machine whatever comes of it: a revocation the issuer refuses or cannot be asked for fails the command after the login is forgotten, and an issuer that names no revocation endpoint leaves the refresh token valid until it expires, which the command says. `OSTREL_TOKEN` overrides the cache in CI.

## MCP

`control.mcp.enabled` (default `true`) serves MCP over Streamable HTTP at `/mcp`. A client signs in as a person does, with a token of an `auth.control` issuer; a 401 names the protected resource metadata at `/.well-known/oauth-protected-resource`, which tells a client where to sign in. That metadata names `control.public_url`. Where it is not set the node serves no metadata (the path answers 404) and a 401 names none, because the address the port bound is not one a client elsewhere can reach; `ostrel config check` warns about it and the node logs the same warning at startup. With `control.public_url` set, `/mcp` answers only the `Host` of that URL and the loopback names of its port, so an in-cluster agent must use the public address; without it any `Host` is answered, which is safe only because every request needs a token.

The tools are the Admin API's reads: `list_contracts`, `get_contract`, `diff_revisions`, `check_contract`, `list_ops`, `get_op_policy`, `list_registrations`, `list_calls`, `get_call`, `list_nodes`, for an operator `get_dedup_record`, and for an admin `get_config` and `list_audit`. A client is offered only the tools its role holds. `cancel_call` exists only where `control.mcp.allow_writes` is `true` and then only for an operator. A payload and a contract push are never offered through MCP. Every call of a tool is audited with the surface `mcp`.

## For those who change the pages

A live page replaces its `#live` region every two seconds. What a person did in the page (the Reveal output, the open dialogs and their results) therefore sits outside `#live`, and `#live` carries `hx-disinherit="hx-select hx-swap"` so that the forms inside it do not inherit its `hx-select`. See [ADR 0604](../adr/0604-a-page-is-a-full-render-that-htmx-swaps-by-live-every-two-seconds-and-a-list-pages-by-cursors-the-query-string.md).
