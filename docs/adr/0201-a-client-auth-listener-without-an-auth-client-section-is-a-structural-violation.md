# 0201. A client-auth listener without an `auth.client` section is a structural violation

- Status: Accepted. Amends [0047](0047-config-structural-validation.md)
- Date: 2026-12-09

## Context

A Listener that requires client auth (`require_client_auth`, true unless the config says otherwise) tells its callers apart by an access token, and a config with no `auth.client` section has no signing keys to issue or validate one. The node refused to start on such a config, but `ostrel config check` accepted it, so the mistake surfaced at rollout instead of in CI.

## Decision

`ClusterConfig::validate` reports, for every Listener of `listeners` that requires client auth while `auth.client` is absent, a violation at `listeners[N].require_client_auth` of kind `NeedsSection { section: "auth.client" }`, in Listener order, beside the other violations of the Listeners. The rule has one home, `ostrel-config`'s validation. The node's startup validates the config before anything else, so the abort it had for this case is deleted.

## Consequences

`config check` and a contract check against a config find the mistake with its path. Every config that has a Listener requiring client auth carries an `auth.client` section or sets `require_client_auth: false` on the Listener, which includes the configs of tests that are not about auth.
