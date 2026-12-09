# 0204. An op quota named like a cluster quota that covers the op warns at a push

- Status: Accepted
- Date: 2026-12-09

## Context

A call holds the cluster quotas whose op globs match its op and the op's own quotas, and a name twice among them ends the call `REJECTED/POLICY_INVALID`. Globs live in the node's config and contracts are pushed separately, so a push could not refuse the clash and the first call found it.

## Decision

A push and a check warn, rule `QUOTA_NAME_CLUSTER`, at the op's `quotas`, for each quota of the op that has the name of a cluster quota one of whose globs matches the op, in the op's order. The warning names the first cluster quota of that name that covers the op and the first of its globs that does. The push still succeeds and a call still ends `REJECTED/POLICY_INVALID` exactly as before.

`ostrel config check` cannot warn: it has the cluster's quotas and no contract, and a clash needs both. The row of the deferred list that asked for the push to read the config is closed by the warning, since the node that answers the push holds the config.

## Consequences

The clash is told when the contract is pushed instead of at its first call. A name one character off, or a glob that does not match the op, never warns.
