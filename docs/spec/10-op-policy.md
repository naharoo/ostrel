# 10. Op Policy — full field reference

## 10.1 Table

"Cluster" = settable in `defaults.op_policy`; "IDL" = settable in `(ostrel.op)` / `(ostrel.service_defaults)`; "Caller" = callers may tighten; "Cap" = bounded by `caps`.

| Field | Built-in default | Cluster | IDL | Caller | Cap |
|---|---|---|---|---|---|
| `dispatch` | `UNICAST` | yes | yes | no | — |
| `delivery` | `AT_MOST_ONCE` | yes | yes | no | — |
| `timeout` | 30s [SD] | yes | yes | shorter only | `max_timeout` |
| `attempt_timeout` | none | yes | yes | no | `max_attempt_timeout` (unset: `timeout` is checked) |
| `wait_for_responder` | 0 | yes | yes | shorter only [SD] | `max_wait_for_responder` |
| `idempotency.key_field` / `key_header` | none | no (per-op only) | yes | key value only | — |
| `idempotency.window` | 1h [SD] | yes | yes | no | `max_dedup_window` |
| `idempotency.scope` | see [§14.3](14-idempotency-dedup.md) | yes | yes | no | — |
| `idempotency.max_cached_result_bytes` | 256KiB [SD] | yes | yes | no | `max_cached_result_bytes` |
| `retry.max_attempts` | 1 | yes | yes | fewer only | `max_retry_attempts` |
| `retry.backoff` | 200ms ×2.0, max 10s, FULL jitter [SD] | yes | yes | no | — |
| `retry.retry_on` | [] | yes | yes | no | safety rule |
| `retry.prefer_different_responder` | true | yes | yes | no | — |
| `max_redeliveries` | 3 [SD] | yes | yes | no | `max_redeliveries` |
| `errors` | [] | no | yes | no | — |
| `authz.call` / `serve` / `cancel` | `auth.authz.default_*` | via `auth.authz` | yes | no | — |
| `expose` | `["internal"]` | yes | yes | no | servability |
| `group_selection` | `ANY` | yes | yes | target group (TARGETED) | — |
| `group_selection.prefer_instance_labels`, `.prefer_instance_wait` | none, 2 s [SD] | yes | yes | no | — ([§11.4](11-call-lifecycle.md)) |
| `collect` | `ALL` | yes | yes | no | — |
| `stream.window_items` | 64 | yes | yes | no | `max_stream_window_items` |
| `stream.window_bytes` | 1MiB [SD] | yes | yes | no | `max_stream_window_bytes` |
| `stream.max_item_bytes` | 1MiB [SD] | yes | yes | no | `max_item_bytes` |
| `stream.max_items` | unlimited | yes | yes | no | — |
| `stream.idle_timeout` | 5m [SD] | yes | yes | no | `max_idle_timeout` |
| `stream.validate_items` | true | yes | yes | no | — |
| `progress_interval` | none | yes | yes | no | — |
| `quotas` | [] (plus cluster `quotas`) | separate ([§26](26-quotas-capacity.md)) | yes | no | — |
| `max_request_bytes` | 1MiB | yes | yes | no | `max_request_bytes` |
| `max_response_bytes` | 1MiB | yes | yes | no | `max_response_bytes` |
| `group_max_in_flight` | unlimited | yes (+ per-group overrides) | yes | no | `max_group_max_in_flight` when set (unlimited then exceeds it) |
| `result_retention` | 15m [SD] | yes | yes | no | `max_result_retention` |
| `encrypt_payloads` | false | yes | yes | no | — |
| `inspectable` | false | yes | yes | no | — |
| `log_payloads` | false | yes | yes | no | — |
| `json_unknown_fields` | `REJECT` | yes | yes | no | — |
| `forward_token` | false | yes | yes | no | — |

A layer sets or overrides a field; it never unsets one. Once the cluster defaults or `(ostrel.service_defaults)` set a field, every op below inherits it and cannot clear it, and an empty list in a lower layer means "not set here", not "empty". [SD] Two things an op inherits are ignored where they do not apply and never refused: a streaming op ignores a `retry.max_attempts` that its cluster or service set, which stays 1 ([ADR 0634](../adr/0634-a-streaming-op-ignores-the-retry-attempts-its-cluster-or-service-set.md)), and a Broadcast op ignores a `group_selection` instance preference that its cluster or service set ([§11.4](11-call-lifecycle.md)); only a value the op sets itself is refused (`RETRY_STREAMS`, `INSTANCE_PREFERENCE_UNICAST_ONLY`, [§9.6](09-registry.md)). A setting that does not suit every op of a layer belongs on the rpcs that need it: idempotency in `(ostrel.service_defaults)` makes every streaming rpc of the service break `IDEMPOTENCY_REQUIRES_UNARY`, and a cluster default `group_selection.target` makes every op not in `TARGETED` mode break `TARGET_ONLY_TARGETED`.

## 10.2 Policy snapshot

At admission, the node serializes the effective policy (after caller tightening) into the call record (`policy` field, protobuf `ostrel.internal.v1.PolicySnapshot` [SD]) together with the contract revision number and content hash. Because the group is not always known at admission (`ANY` selection, unassigned queues), the snapshot carries `group_max_in_flight` as a **map** `{default, per_group: {group → limit}}` resolved from the op policy and `config.groups.overrides`; the limit for a group is looked up when an invocation is claimed. Every later decision about that call (retries, redelivery, dedup behaviour, stream limits, retention) uses the snapshot, never the current registry state.

## 10.3 Caller tightening

Call options that callers may set (gRPC `CallHeader`, HTTP headers, SDK builder):

| Option | Rule |
|---|---|
| `timeout` | `min(caller, policy.timeout)` in whole milliseconds, a caller's fraction of a millisecond rounded down so that the deadline is exactly the snapshot's timeout after the admission; values ≤ 0, and values under a millisecond, → `REJECTED/INVALID_ARGUMENT`. |
| `wait_for_responder` | `min(caller, policy.wait_for_responder)` [SD]. |
| `max_attempts` | `min(caller, policy.retry.max_attempts)`, minimum 1. |
| `target_group` | allowed only when `group_selection.mode = TARGETED`; if the op defines a `target` expression, the caller's value must equal the computed group ([§11.4](11-call-lifecycle.md)); otherwise `REJECTED/INVALID_ARGUMENT`. |
| `idempotency_key` | required when `key_header` mode ([§14.2](14-idempotency-dedup.md)); ignored with a warning when `key_field` mode. |

Looser values are clamped silently to the policy (the effective values are returned in the `Accepted` frame so callers can see them).
