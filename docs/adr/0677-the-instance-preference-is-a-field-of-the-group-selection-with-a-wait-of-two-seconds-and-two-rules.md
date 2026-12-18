# 0677. The instance preference is a field of the group selection, with a wait of two seconds and two rules

- Status: Accepted
- Date: 2026-12-17

## Context

The Backend takes the preference as data ([ADR 0676](0676-an-invocation-that-prefers-instance-labels-is-kept-from-the-registrations-without-them-for-a-wait-and-then-taken-by-any.md)); an op needs a way to say it, at the op, its service or the cluster.

## Decision

- **Where.** `group_selection.prefer_instance_labels` (a map) and `group_selection.prefer_instance_wait` (a duration), beside `mode`, `preferred` and `target`: `options.proto`, the policy layer of an op, a service and the cluster defaults (the config keys of `defaults.op_policy.group_selection`), the effective policy with its source layers, the policy snapshot (`prefer_instance_labels`, `prefer_instance_wait_ms`) and the Admin API's effective policy. It is independent of the mode: it orders the registrations of whichever group the mode chose. A higher layer's non-empty labels replace the lower's whole, as the lists do; the wait is a field of its own. The builtin is no labels and a wait of 2 s [SD]: long enough for a registration that carries the labels to claim at its claim tick, short enough to be a delay and not an outage.
- **Rules.** `INSTANCE_PREFERENCE_UNICAST_ONLY`: an op that sets labels itself is unicast; one that inherits them from its service or the cluster and is a Broadcast ignores them (a cluster-wide zone preference must not invalidate the Broadcast ops of a contract, which the zone scenario found at once), as a streaming option a request-response op inherits is ignored. `INSTANCE_PREFERENCE_WAIT`: a unicast op's wait is above zero and at most one minute [SD], since a longer wait is a stranded call under another name. Labels with an empty name or value are refused when the options are read. A wait without labels is no preference and is not looked at.
- **The snapshot.** Written with the call at admission: the labels, and the wait in milliseconds only where there are labels (0 otherwise, so the snapshot of a call without a preference is what it was except for two empty fields). The core makes the `InstancePreference` of a unicast call from its snapshot, at admission and again from the record for a reaper's dispatch, and none for a branch or a Broadcast.
- **Canonical config.** The two keys are not written when unset, so the canonical form and the hash of a config that sets neither are unchanged.

## Consequences

An op can be steered to a zone with one line of contract or config; a cluster-wide default is safe for every op it cannot apply to.
