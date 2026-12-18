# 0678. The UI is on by default, and config check refuses a node that serves it without the keys it needs

- Status: Accepted. Amends [0606](0606-the-ui-is-mounted-by-a-node-where-control-ui-enabled-is-true-whose-default-stays-false-until-the-last-stage.md): the default of `control.ui.enabled` is true.
- Date: 2026-12-17

## Context

ADR 0606 mounted the UI where `control.ui.enabled` is true and left the default false until the last stage. A UI that is on by default but lacks `control.public_url`, `control.session.cookie_key_*` or `auth.control.ui` would serve a sign-in that cannot work, and an MCP endpoint without `control.public_url` cannot name its protected resource.

## Decision

`control.ui.enabled` defaults to true. `ostrel config check` REFUSES, as a violation naming the key and the way out ("set `control.ui.enabled` to false"), a node that asks a token of its control port, serves the UI and lacks any of `control.public_url`, `control.session.cookie_key_env|file` or `auth.control.ui`. It WARNS `MCP_RESOURCE_UNNAMED` where MCP is on and `control.public_url` is unset: MCP still works, only its resource metadata is unnamed, so that is not a guarantee weakened. A dev node (control tokens read unverified) and a config with no `auth.control` are exempt. The examples under `deploy/examples` carry the three keys, the cookie key and the UI client secret.

## Consequences

A node whose file says nothing about the UI now refuses to start until the three keys are set or the UI is turned off; the e2e nodes that have no login turn it off. Refusing rather than warning is chosen because a half-configured UI is reachable and cannot be signed in to.
