# 0416. The control port tells anyone the issuer and the client id the CLI logs in with

- Status: Accepted. Amended by [0438](0438-a-login-says-which-server-the-token-is-for-and-which-issuer-is-asked-before-the-code.md), [0439](0439-auth-control-cli-takes-the-scopes-the-login-asks-for-the-audience-stays-unserved.md)
- Date: 2026-12-15

## Context

`ostrel ctl login` needs the issuer and the client id of `auth.control.cli` ([§25.4](../spec/25-auth.md)), and a person who has no token cannot ask the Admin API for them: every route of [§29.1](../spec/29-control-plane.md) asks for a bearer token. [Decision 13 of M6](https://github.com/naharoo/ostrel/blob/ed92c607d/docs/milestones/M6.md) has the CLI learn both from an unauthenticated discovery document on the control port. `auth.control.cli` names a control issuer and a client id, and a public client has no secret.

## Decision

- **`GET /api/v1/login`** answers `{"issuer": "<url>", "clientId": "<id>"}`, `issuer` being the URL of the Control auth issuer that `auth.control.cli.issuer` names. It carries no `scopes` or `audience`: the config has neither, and a member nothing fills is not served.
- **It asks for no token**, ignores one that is presented, and is the one Admin API route besides health that does not. It is not audited, refused or not: it answers static configuration and has nothing to protect or to attribute.
- **A node whose config has no `auth.control.cli`** answers 404 with the problem type `urn:ostrel:control:not-found`, title `Not found` and the detail ``this control plane configures no `auth.control.cli`: use `OSTREL_TOKEN` ``. Any method but GET answers 405.
- The route is a router of its own, merged beside the gated routes by the node, so that no gated route can come to answer without a token and the route table of [§29.1](../spec/29-control-plane.md) stays the table of gated routes.

## Consequences

Anyone who can reach the control port learns which IdP its people log in with and the public client id, both of which the login page of that IdP shows anyway. The CLI needs one URL, the control plane's, to log in.

## Alternatives considered

- Naming the issuer in a CLI flag or variable: refused, because every person would need to know a URL the cluster already knows.
- A `gated` route open to every role: refused, because a person with no token has no role to be resolved.
