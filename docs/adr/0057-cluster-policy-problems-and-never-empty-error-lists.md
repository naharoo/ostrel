# 0057. Cluster policy problems and never-empty error lists

- Status: Proposed
- Date: 2026-12-03

## Context

[ADR 0048](0048-op-policy-model-layer-merge-and-caps.md) said that a group override with an empty `ops` list "is left to structural validation; here it matches no op". [ADR 0054](0054-typed-config-values-and-config-on-proto.md) then reduced `ClusterPolicyError` to a list of cap violations. Structural validation rejects an empty `ops` list (`groups.overrides[].ops`), but `ClusterPolicy::from_config` and `ClusterPolicy::new` still accept a config that skipped it: `ClusterConfig::from_yaml` does not validate, and `GroupOverride` has public fields. An override that names a group and a limit but applies to no op hides the operator's mistake.

`CapsExceeded`, `InvalidOptions` and `ClusterPolicyError` documented their lists as never empty, but the lists were public `Vec`s that anyone could build empty. Each type also had its own copy of the code that joins the entries with `; `.

Caps compared `LimitValue`s with a derived `Ord`, which orders across variants: every duration is below every size, and every size is below every count. A field paired with a cap of another unit compiled and compared without any error.

## Decision

- `ClusterPolicy` rejects an override with an empty `ops` list as `ClusterPolicyProblem::OverrideWithoutOps { index, group }`. `index` is the entry's position in `groups.overrides`, so the message names the key `groups.overrides[<index>].ops`, as structural validation does.
- `ClusterPolicyError` lists `ClusterPolicyProblem`s: `CapExceeded(CapViolation)` and `OverrideWithoutOps`. Every problem is reported together. The cap violations of the defaults come first, in cap order, followed by each override's problems in file order. For each override, the empty-`ops` problem comes before its cap violation. The message prefix is `invalid cluster Op Policy:`.
- The lists in `CapsExceeded`, `InvalidOptions` and `ClusterPolicyError` are private fields of the crate-internal type `NonEmpty<T>`. `NonEmpty::new` returns `None` for an empty list, so these errors cannot be built without a problem. Callers read the lists through `violations()` and `problems()`. `NonEmpty`'s `Display` is the one place that joins entries with `; `.
- `LimitValue` is only for reporting and no longer implements `Ord`. A capped value is compared with its cap by a generic function that takes both as the same type: `Duration`, `ByteSize` or `u32`. Pairing a field with a cap of another unit does not compile.

## Consequences

- The behaviour no longer depends on whether a caller ran `ClusterConfig::validate` first: an override without ops is rejected either way.
- `ClusterPolicyError` changes shape again. Code that read `.violations` now matches `ClusterPolicyProblem::CapExceeded`. No crate outside `ostrel-registry` used it.
- Callers outside the registry can read these errors but cannot build them.

## Alternatives considered

- **Keep "applies to no op".** Rejected: the override is an operator mistake that tightens nothing and would pass without notice.
- **A `CapsExceeded::new(Vec) -> Option<Self>` on each error.** Rejected: it repeats one rule three times, and the `NonEmpty` type also carries the shared `; ` display.
