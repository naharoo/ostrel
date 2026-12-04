# 0057. Cluster policy problems, never-empty error lists and caps on unlimited values

- Status: Proposed
- Date: 2026-12-03

## Context

[ADR 0048](0048-op-policy-model-layer-merge-and-caps.md) said that a group override with an empty `ops` list "is left to structural validation; here it matches no op". [ADR 0054](0054-typed-config-values-and-config-on-proto.md) then reduced `ClusterPolicyError` to a list of cap violations. Structural validation rejects an empty `ops` list (`groups.overrides[].ops`), but `ClusterPolicy::from_config` and `ClusterPolicy::new` still accept a config that skipped it: `ClusterConfig::from_yaml` does not validate, and `GroupOverride` has public fields. An override that names a group and a limit but applies to no op hides the operator's mistake.

`CapsExceeded`, `InvalidOptions` and `ClusterPolicyError` documented their lists as never empty, but the lists were public `Vec`s that anyone could build empty. Each type also had its own copy of the code that joins the entries with `; `.

Caps compared `LimitValue`s with a derived `Ord`, which orders across variants: every duration is below every size, and every size is below every count. A field paired with a cap of another unit compiled and compared without any error.

ADR 0048 let "none" and "unlimited" values pass every cap. An operator who set `caps.max_group_max_in_flight` therefore got no bound on any op that left `group_max_in_flight` unlimited, and an op without `attempt_timeout` passed `max_attempt_timeout` whatever its `timeout`. Capping those values directly was not possible, because two built-in defaults would exceed their default caps (spec [§10.1](../spec/10-op-policy.md) and [§7.4](../spec/07-configuration.md)): `attempt_timeout` is unset while `max_attempt_timeout` defaults to `max_timeout` (4h), and `group_max_in_flight` is unlimited while `max_group_max_in_flight` defaulted to 100000. These are the only capped fields that can be unset or unlimited; a group override's limit is always a number. The maintainer decided how each is treated.

## Decision

- `ClusterPolicy` rejects an override with an empty `ops` list as `ClusterPolicyProblem::OverrideWithoutOps { index, group }`. `index` is the entry's position in `groups.overrides`, so the message names the key `groups.overrides[<index>].ops`, as structural validation does.
- `ClusterPolicyError` lists `ClusterPolicyProblem`s: `CapExceeded(CapViolation)` and `OverrideWithoutOps`. Every problem is reported together. The cap violations of the defaults come first, in cap order, followed by each override's problems in file order. For each override, the empty-`ops` problem comes before its cap violation. The message prefix is `invalid cluster Op Policy:`.
- The lists in `CapsExceeded`, `InvalidOptions` and `ClusterPolicyError` are private fields of the crate-internal type `NonEmpty<T>`. `NonEmpty::new` returns `None` for an empty list, so these errors cannot be built without a problem. Callers read the lists through `violations()` and `problems()`. `NonEmpty`'s `Display` is the one place that joins entries with `; `.
- **An unset `attempt_timeout` is bounded by the op's `timeout`**, because an attempt cannot outlive its call. When `attempt_timeout` is unset, the effective `timeout` is checked against `max_attempt_timeout`. The violation names the bound it used and the layer of the `timeout`: `attempt_timeout = unset, bounded by timeout = 6h (from op) exceeds caps.max_attempt_timeout = 4h`. While `max_attempt_timeout` is unset it equals `max_timeout`, so a `timeout` above `max_timeout` is then reported twice: once on its own and once as the bound of the unset `attempt_timeout`.
- **`caps.max_group_max_in_flight` is optional with no default.** This changes the spec's `[SD]` default of 100000. While it is unset, nothing bounds `group_max_in_flight`. Once an operator sets it, an unlimited default limit exceeds it like a value above it (`group_max_in_flight = unlimited (from builtin) exceeds caps.max_group_max_in_flight = 100`), and so does any override or per-group limit above it. A cluster that sets the cap therefore needs a finite `defaults.op_policy.group_max_in_flight`, or every op must set one.
- `CapViolation.value` is an `ExceedingValue`: `Set(LimitValue)`, `Unlimited`, or `UnsetBoundedBy { field, bound }`.
- `LimitValue` is only for reporting and no longer implements `Ord`. A capped value is compared with its cap by a generic function that takes both as the same type: `ConfigDuration`, `ByteSize` or `u32`. Pairing a field with a cap of another unit does not compile.

## Consequences

- The behaviour no longer depends on whether a caller ran `ClusterConfig::validate` first: an override without ops is rejected either way.
- `ClusterPolicyError` changes shape again. Code that read `.violations` now matches `ClusterPolicyProblem::CapExceeded`. No crate outside `ostrel-registry` used it.
- Callers outside the registry can read these errors but cannot build them.
- A cap the operator sets now always holds. Setting `max_group_max_in_flight` without a finite cluster default rejects the cluster config with source `builtin`, which tells the operator which default to set.
- Configs that relied on the 100000 default cap lose it. That cap only ever bounded explicit values, so no op that was accepted before is rejected now. An op with an unset `attempt_timeout` and a `timeout` above an explicitly lowered `max_attempt_timeout` is now rejected.

## Alternatives considered

- **Keep "applies to no op".** Rejected: the override is an operator mistake that tightens nothing and would pass without notice.
- **Capping unlimited values while keeping the 100000 default cap.** Rejected: the built-in unlimited `group_max_in_flight` would exceed it, so every op that does not set the field would be rejected.
- **A finite built-in `group_max_in_flight` or `attempt_timeout`.** Rejected: it changes product defaults in spec [§10.1](../spec/10-op-policy.md).
- **A `CapsExceeded::new(Vec) -> Option<Self>` on each error.** Rejected: it repeats one rule three times, and the `NonEmpty` type also carries the shared `; ` display.
