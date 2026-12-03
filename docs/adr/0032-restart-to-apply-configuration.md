# 0032. Restart to apply configuration

- Status: Accepted
- Date: 2026-12-03

## Context

L82 ([0010](0010-configuration-layers.md)) and L101 ([0012](0012-authentication-and-authorization.md)) say cluster config and the client registry require a restart, and L101 mentions "UI overrides later". Hot reload and UI editing would add consistency problems across Nodes. The v1 scope must be explicit.

## Decision

In v1 the client registry and all cluster config are applied on restart only. There is no hot reload of client registry files and no configuration editing from the UI. Both are deferred.

## Consequences

- Configuration is read once at startup, which keeps Nodes simple and consistent with their ConfigMap.
- Disabling a client or changing a cap requires a rolling restart.
- The Control plane shows cluster config read-only (L128).
