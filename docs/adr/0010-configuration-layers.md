# 0010. Configuration layers

- Status: Accepted. Restart-only application of cluster config confirmed in [0032](0032-restart-to-apply-configuration.md)
- Date: 2026-12-03

## Context

Operation behaviour is set in several places: built-in defaults, the operator's cluster config, the contract author's IDL options, the Responder's own settings and the individual Caller. This decision fixes the layers, their precedence, who may narrow what, and how violations are reported. These items come from the former ledger section "Config".

## Decision

- **L82.** All op-applicable configs configurable both globally (cluster) and per op. Layers: built-in defaults → cluster config (ConfigMap file, restart required) → per-op IDL options. Cluster config can set hard caps (e.g. max_timeout); op exceeding a cap is rejected at registration, not clamped. IDL/registry changes live, no restart.
- **L83.** Callers can only tighten Op Policy (shorter timeout, fewer retries); longer values clamped to policy.
- **L84.** Contract holds op-wide settings (exchange pattern, dispatch, delivery, timeout, idempotency, dedup window, retry, errors, authz, visibility, group selection, collect, wait_for_responder, stream limits, progress_interval, caller quotas). Responder app holds instance settings: capacity (credits), group membership, which ops it serves (subset allowed), drain timeout, instance labels (version, zone, node). Cluster config: lease TTL & heartbeat interval, caps on responder settings (e.g. max_capacity_per_session). Responder settings only narrow; validated against caps at registration.
- **L85.** `group_max_in_flight` per-group concurrency limit: in Op Policy, per-group override in cluster config; enforced like a concurrency quota.

## Consequences

- The effective Op Policy is a merge of layers that the Registry computes at push time, and the Control plane can show the source layer of each value (L128).
- Cap violations fail loudly at push or registration rather than being silently clamped; only Caller overrides are clamped.
- Cluster config changes need a restart, while contract changes do not, so the two kinds of change have different rollout paths.
