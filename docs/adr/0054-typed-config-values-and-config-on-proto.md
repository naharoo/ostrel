# 0054. Typed config values, and `ostrel-config` on `ostrel-proto`

- Status: Accepted
- Date: 2026-12-03

## Context

Both foundation crates, `ostrel-proto` and `ostrel-config`, were forbidden to depend on any other Ostrel crate ([ADR 0023](0023-clean-architecture-crate-dependency-rule.md)). That rule had three costs:

- `ostrel-config` mirrored the Op Policy enums of `ostrel/options.proto` ([ADR 0043](0043-config-yaml-parsing-and-schema-interpretation.md)), and `ostrel-registry` kept a `proto_enums` module mapping the protobuf enums onto the mirrors ([ADR 0048](0048-op-policy-model-layer-merge-and-caps.md)).
- Config fields that name groups (`groups.overrides[].group`, `defaults.op_policy.group_selection.preferred`) stayed strings, because `GroupName` lives in `ostrel-proto`. Only an empty group was rejected in config ([ADR 0047](0047-config-structural-validation.md)), so `group: Billing` passed `ClusterConfig::validate` and failed later, in the registry.
- Op glob fields (`groups.overrides[].ops`, `quotas[].ops`) also stayed strings. Structural validation parsed them as `OpGlob` and threw the result away, then the registry parsed them again. Both places had to agree, and the registry had to report problems that a validated config cannot have.

## Decision

- **`ostrel-config` may depend on `ostrel-proto`.** The maintainer approved this edge, and `docs/architecture/dependency-rules.toml` gains only this edge. `ostrel-proto` depends on no Ostrel crate, so the edge cannot form a cycle. Both crates stay in the foundation layer, and `ostrel-config` still uses no I/O framework.
- **Config holds validated values as their types**, parsed once when the file is read:

  | Key | Type |
  |---|---|
  | `groups.overrides[].ops`, `quotas[].ops` | `Vec<OpGlob>` |
  | `groups.overrides[].group` | `GroupName` |
  | `defaults.op_policy.group_selection.preferred` | `Vec<GroupName>` |
  | `defaults.op_policy.dispatch`, `delivery`, `retry.backoff.jitter`, `retry.retry_on`, `group_selection.mode`, `collect.policy`, `json_unknown_fields` | the `ostrel/options.proto` enums (`ostrel_proto::ostrel::Dispatch`, …, `group_selection::Mode`, `collect::Policy`) |

  An invalid value is a parse error at its YAML location. The message names what was expected and why, for example `invalid value: string "Billing", expected a group name (group name must start with a lowercase ASCII letter or digit, found 'B')`. For a list entry, the location is the entry. For a mapping value, it is the key.
- **The YAML spelling of the enums does not change.** It is still the protobuf value name (`AT_LEAST_ONCE`, `FIRST_OK`), read with the generated `from_str_name`. The zero value (`*_UNSPECIFIED`) means "unset" in protobuf, and config leaves a field unset by omitting the key, so the zero value's name is rejected like any unknown name. The error lists the accepted names. Lowercase spellings and numbers are rejected. YAML `null` is still unset.
- **The serde glue has one home.** The `parsed` module of `ostrel-config` reads a type that config does not own through a private `Parsed<T>` wrapper (`value`, `optional`, `list` for `deserialize_with`). It also reads any `FromStr` type with a location-keeping error (`parsed::from_str`, also used by `OpGlob`). The `proto_enum` module implements reading by protobuf name once, generically over the generated enums.
- **The registry reads protobuf enum numbers with one rule.** Contract options (`(ostrel.op)`, `(ostrel.service_defaults)`) carry enum numbers. The registry's `specified` function treats the zero value as absent and returns a number the enum does not define as the error. `proto_enums` is deleted.
- **The default `expose` label has one home**: `ostrel_config::DEFAULT_EXPOSE_LABEL` (`"internal"`). Listener defaults and the built-in Op Policy both use it.
- Visibility labels (`expose`) stay strings. The spec defines no label grammar, so a label newtype would only check for emptiness. Structural validation already does that check, and contract options carry labels as plain strings too.

### Checks removed because they can no longer fail

- `ostrel-config` structural validation: `ViolationKind::InvalidOpGlob`, the per-entry op glob check of groups and quotas, and the empty-group check of `groups.overrides[].group`. The checks that an `ops` list is not empty and that `group_max_in_flight` ≥ 1 stay.
- `ostrel-registry`: `ClusterPolicyProblem` and its variants `InvalidDefault` (only an invalid cluster `preferred` group could cause it), `InvalidOverrideGroup` and `InvalidOverrideGlob`. `PolicyLayer::from_cluster_defaults` is now infallible. `ClusterPolicy` keeps the config's `GroupOverride`s instead of a parsed copy. `ClusterPolicyError` now lists only the cap violations of the cluster defaults and the group overrides.
- `ostrel-config`'s mirrored enums `Dispatch`, `Delivery`, `Jitter`, `RetryOn`, `GroupSelectionMode`, `CollectPolicy` and `JsonUnknownFields`.

## Consequences

- A configuration that loads has valid groups, op globs and enums. `ClusterPolicy` cannot meet an unparsed value, even when a config skips structural validation (`ClusterConfig::from_yaml`, struct literals).
- The protobuf enums include their `Unspecified` variant, so `OpPolicyDefaults` and `EffectiveOpPolicy` can represent it, even though neither config parsing nor contract option reading ever produces it. Code that matches on these enums needs an `Unspecified` arm. That arm is unreachable for values read through config or the registry.
- Changing a value name in `options.proto` changes the accepted config spelling too. Before, the mirror would have kept the old spelling until someone updated it.
- `ostrel-config`'s public API changes: the mirrored enums are gone, and `GroupOverride`, `QuotaConfig` and `GroupSelectionDefaults` expose typed fields. `ostrel-registry`'s `ClusterPolicyError` changes shape. No crate outside these two used the removed items.

## Alternatives considered

- **Keep the mirrors and the mapping.** This keeps `ostrel-config` independent, but leaves three copies of every enum and keeps the double parse of globs and group names.
- **Generate serde implementations for the protobuf enums in `ostrel-proto`.** That would put serde and the config spelling rules into the protocol crate, for the sake of one consumer.
- **A visibility label newtype.** No grammar to enforce; see above.
