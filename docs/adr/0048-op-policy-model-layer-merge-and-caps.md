# 0048. Op Policy model, layer merge and caps

- Status: Accepted. Amended by [0054](0054-typed-config-values-and-config-on-proto.md): protobuf enums and typed overrides. Amended by [0056](0056-config-value-types-after-the-config-audit.md): whole-millisecond durations. Amended by [0057](0057-cluster-policy-problems-and-never-empty-error-lists.md): an override without ops is rejected, and caps bound unset and unlimited values
- Date: 2026-12-03

## Context

`ostrel-registry` resolves the effective Op Policy of every op ([spec §7.2](../spec/07-configuration.md)): built-in defaults, then `defaults.op_policy`, then the service's `(ostrel.service_defaults)`, then the rpc's `(ostrel.op)`, then `groups.overrides` for `group_max_in_flight` only. Each resolved field records its source layer, and the result is checked against `caps` ([§7.3](../spec/07-configuration.md)), rejecting rather than clamping. [§10.1](../spec/10-op-policy.md) lists the fields and built-in defaults, and [§10.2](../spec/10-op-policy.md) requires `group_max_in_flight` to be resolved into a default limit plus per-group limits.

The spec does not say how contract option strings are parsed, how `auth.authz` takes part in the merge, how overlapping overrides combine, or how caps treat values that mean "none" or "unlimited". [ADR 0043](0043-config-yaml-parsing-and-schema-interpretation.md) left merging and caps to the registry, and the Op Policy enums in `ostrel-config` mirror the protobuf enums because a foundation crate may not depend on `ostrel-proto`.

## Decision

### Model

- `EffectiveOpPolicy` mirrors `OpOptions` in nested structs. Every leaf field is a `Sourced<T>` (value plus `SourceLayer`). `field_sources()` lists the source of every `PolicyField` for display. `SourceLayer` has the spec's names: `builtin`, `cluster`, `service`, `op`, `group_override` and `caller`. The registry never assigns `caller`; core uses it for caller tightening.
- Values reuse the typed values of `ostrel-config` (`Dispatch`, `Delivery`, `Jitter`, `RetryOn`, `GroupSelectionMode`, `CollectPolicy`, `JsonUnknownFields`, `ByteSize`, `CelExpression`). A third copy of the enums is not created. The one mapping from the protobuf enums to these types is the registry's `proto_enums` module.
- Durations are `std::time::Duration`. Sizes are `ByteSize`. Group names in `group_selection.preferred` and in overrides are `GroupName`. Counts are plain integers. "None" and "unlimited" are `None`: `attempt_timeout`, `idempotency` key source, `group_selection.target`, `collect.quorum`, `stream.max_items`, `progress_interval`, and the default `group_max_in_flight` limit.
- CEL fields (`idempotency.scope`, `authz.*`, `group_selection.target`) are carried as text, not compiled.
- `quotas` are carried as the declared `ostrel.Quota` messages and `errors` as message type names. Validation belongs to the semantic rules `QUOTA_DEFINITION` and `ERRORS_RESOLVE`.
- Values that semantic rules judge are carried unchanged, so those rules can report them with their codes. Examples: `retry.max_attempts: 0` (`RETRY_VALUES`), `collect.quorum: 0` (`QUORUM_VALUE`), a `multiplier` below 1, and stream options on a request-response op. Whether `stream` and `idempotency` apply to an op is decided when the policy snapshot is built.

### Reading contract options

- Duration strings are parsed with `ostrel_config::parse_duration`, the grammar config durations use ([ADR 0049](0049-ostrel-duration-grammar.md)), so one duration text means the same in YAML and in IDL; `1h30m` is accepted and `1h 30m` is rejected. Its `DurationError` is the `source` of `OptionErrorKind::InvalidDuration`.
- `*_UNSPECIFIED` means absent. An enum number the proto does not define is rejected (`UnknownEnumValue`), and so is a `*_UNSPECIFIED` entry inside `retry.retry_on`.
- `idempotency { key_header: false }` is rejected (`KeyHeaderFalse`). It sets the `source` oneof but selects no key, so it is neither an idempotent op nor an absent field.
- Every problem in both contract layers is reported together, each with its layer and `PolicyField`.

### Merge

- A field present in a higher layer replaces the lower value and its source. For scalars, present means proto3 `optional` presence or a non-`UNSPECIFIED` enum. Message fields merge leaf by leaf. A non-empty repeated field replaces the whole lower list, and an empty one inherits. An explicit `false` or `0` overrides like any other value.
- `auth.authz` is the cluster layer for `authz.call`, `serve` and `cancel`. The built-in rules are the `auth.authz` defaults of `ostrel-config`. A configured rule whose text differs from its built-in text has source `cluster`. An unchanged rule has source `builtin`, even if the file restates it.
- The built-in default of `idempotency.scope` is `ostrel_auth::cel::DEFAULT_SCOPE_EXPRESSION`, the one home of the default dedup scope expression.

### Group overrides

- An override changes only `group_max_in_flight.per_group`, never the default limit or any other field. An entry applies to an op when any of its globs matches the op.
- Globs are `ostrel_config::OpGlob`, the one op glob definition ([ADR 0047](0047-config-structural-validation.md)), matched against the OpId text.
- `ClusterPolicy` accepts a `ClusterConfig` that may not have gone through structural validation (`ClusterConfig::from_yaml` and struct literals skip it). It therefore parses override globs and group names itself and reports failures as typed problems instead of assuming them valid. Structural validation checks only that an override group is non-empty, so the group-name format is checked only here. An override with an empty `ops` list is left to structural validation; here it matches no op, which loosens no limit.
- When several overrides for one group match an op, the lowest limit wins. File order never loosens a concurrency limit.

### Caps

- Caps apply to resolved values: `timeout`, `attempt_timeout` (`caps.max_attempt_timeout`, which defaults to `max_timeout`), `wait_for_responder`, `idempotency.window`, `idempotency.max_cached_result_bytes`, `retry.max_attempts`, `max_redeliveries`, `stream.window_items`, `stream.window_bytes`, `stream.max_item_bytes`, `stream.idle_timeout`, `max_request_bytes`, `max_response_bytes`, `group_max_in_flight` (the default limit and every per-group limit) and `result_retention`. `max_capacity_per_session` bounds a Responder setting and is not checked here.
- Cap messages render durations with `ostrel_config::format_duration` in the canonical form (`4h1ms`). A duration with a sub-millisecond remainder cannot come from a parsed value; if one is constructed directly it renders exactly (`1.500000001s`) instead of failing or rounding, so a message never shows an exceeding value equal to its cap.
- A value equal to its cap passes. Every value above its cap is reported as a `CapViolation` naming the field, the group if any, the value, its source layer, the cap's config key and the cap value. Nothing is clamped.
- Superseded by [0057](0057-cluster-policy-problems-and-never-empty-error-lists.md): ~~"None" and "unlimited" are bounded by no cap.~~ An unset `attempt_timeout` is bounded by `timeout`, and `max_group_max_in_flight` is optional; once set, an unlimited `group_max_in_flight` exceeds it.
- `ClusterPolicy::new` implements "`defaults.op_policy` within caps". It checks built-in defaults merged with the cluster layer, and every override limit, against `caps`. A built-in value above a lowered cap is rejected with source `builtin`, because every op that does not set the field would inherit it. For example, `caps.max_timeout: 10s` needs `defaults.op_policy.timeout` of 10s or less. Caps are checked only when the defaults and overrides could be read. The same `check_caps` serves contract push and check, and the startup re-validation that marks ops INVALID.

## Consequences

- The UI and Admin API can show the source of every field, and of every per-group limit, without recomputing anything.
- Contract push needs a `ClusterPolicy` built from the running config. A config that fails `ClusterPolicy::new` cannot serve any op, so `config check` and startup must call it.
- Responsibilities shared with other work: authorization evaluation can use the resolved `authz` rules instead of falling back to `auth.authz` itself.
- Restating a built-in `auth.authz` rule in the file is shown as `builtin`, which is the effective truth but may surprise an operator.

## Alternatives considered

- **Domain enums of the registry's own.** Rejected: a third copy of seven enums, kept in sync by hand with no gain in typing.
- **Clamping or ignoring unlimited values against caps.** Rejected: the spec requires rejection, and capping "unlimited" contradicts the spec's own defaults.
- **Last matching override wins.** Rejected: a later, broader entry could raise a limit that an earlier, narrower entry set deliberately.
- **Rejecting overlapping overrides for one group.** Rejected: whether globs overlap depends on op names that config check cannot know.
- **Attributing every `auth.authz` rule to `cluster`.** Rejected: a cluster that never configured authorization would show its deny-by-default rules as operator decisions.
