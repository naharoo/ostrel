# 0056. Config value types after the config audit

- Status: Accepted
- Date: 2026-12-03

## Context

An audit of `ostrel-config` found several ways its types allowed states that the rules forbid, or wrote the same knowledge twice:

- Every duration the grammar of [ADR 0049](0049-ostrel-duration-grammar.md) produces is a whole number of milliseconds, but config fields, the registry's Op Policy and `LimitValue` held `std::time::Duration`. So `format_duration` had to refuse a sub-millisecond part (`DurationFormatError::SubMillisecond`), and the registry had to render such a value exactly instead ([ADR 0048](0048-op-policy-model-layer-merge-and-caps.md)), for a state no parsed value can reach.
- Secret resolution took a `SecretSource` trait with `ProcessSecretSource` as its only real implementation ([ADR 0043](0043-config-yaml-parsing-and-schema-interpretation.md)). `AGENTS.md` allows only the `Backend`, `Clock` and `KeyProvider` ports as abstraction seams, while `CODESTYLE.md`, `ARCHITECTURE.md` and [ADR 0023](0023-clean-architecture-crate-dependency-rule.md) also allowed a trait for "a genuine test seam".
- `Condition`'s `Display` re-spelled the serde names of six config enums by hand.
- `ByteSize::from_kib` and `from_mib` multiplied a `u64` without a check.
- `ostrel_config::CelLimits` and `ostrel_auth::cel::CelLimits` shared a name, and the second converted from the first.

## Decision

- **`ConfigDuration`** is the duration type of config, contract options and duration headers: a whole number of milliseconds, up to `ConfigDuration::MAX` (`Duration::MAX` without its sub-millisecond part). `parse_duration` returns it, it deserializes from a YAML string directly, and it displays in the canonical grammar form. `format_duration` is infallible, and `DurationFormatError` is gone. Its constructors are `from_millis(u64)`, `from_secs(u64)`, and `from_mins`, `from_hours` and `from_days` taking a `u32`, so none can overflow. `checked_mul` is the only arithmetic it offers. Code that measures time converts it with `Duration::from` or `as_duration`. Every config field, the registry's `EffectiveOpPolicy` and `PolicyLayer`, and `LimitValue::Duration` hold `ConfigDuration`, which is the duration type the registry's caps compare (`From<ConfigDuration> for LimitValue`); the registry's sub-millisecond rendering is deleted, and an unset `attempt_timeout`'s bounding `timeout` renders in the canonical form too. `ViolationKind::HeartbeatTooLong` displays its durations in the grammar (`1s500ms`) instead of `Debug` form.
- **Seams stay strict.** The only traits that abstract over an implementation are the `Backend`, `Clock` and `KeyProvider` ports. Code whose I/O tests must replace takes plain functions or values as parameters, at most grouped in a small struct of function fields, never a new trait. `SecretSource` is now such a struct: `env_var: &dyn Fn(&str) -> Option<OsString>` and `read_file: &dyn Fn(&Path) -> io::Result<Vec<u8>>`. `SecretSource::PROCESS` reads the real process environment and filesystem, and replaces `ProcessSecretSource`. `SecretRef::resolve(&self, &SecretSource<'_>)` keeps its shape. `CODESTYLE.md` and `ARCHITECTURE.md` say the same.
- **One name per config enum value.** The crate-private `config_enum!` macro declares each config-owned enum with each variant's config name beside it, and derives `ALL`, `name()`, `Display` and `Deserialize` from that one spelling. It applies to `BackendKind`, `RedisMode`, `ListenerKind`, `QuotaKind`, `QuotaMode`, `KeyProviderKind`, `DekScope`, `OtlpProtocol` and `SigningAlgorithm`. Accepted spellings do not change. An unknown name is now reported as an invalid value listing the accepted names (``invalid value: string "postgres", expected one of `memory`, `redis` ``), the same form as the protobuf enums of [ADR 0054](0054-typed-config-values-and-config-on-proto.md), instead of the derived unknown-variant message.
- **Byte sizes cannot overflow when built in code.** `ByteSize::from_kib` and `from_mib` take a `u32`, so the product always fits in a `u64`. Parsing a size string still reports `ByteSizeError::Overflow`.
- **`CelLimitsConfig`** is the type of the `auth.cel` section. `ostrel_auth::cel::CelLimits: TryFrom<&ostrel_config::CelLimitsConfig>` builds the evaluation limits from it.
- `LoadError` and `SecretResolutionError` implement `PartialEq`, comparing `io::Error`s by kind, and match every variant explicitly, so a new variant fails to compile there.

## Consequences

- A sub-millisecond duration cannot reach config, the Op Policy or a cap message, so nothing renders or refuses one.
- Consumers that measure time call `Duration::from(config_duration)`. `ostrel-auth` does so for the CEL evaluation timeout.
- Users of `SecretSource` pass `&SecretSource::PROCESS` in production and build a `SecretSource` from two closures in tests. Work that implemented the trait (a fake source) or took `&impl SecretSource` changes to the struct.
- A config enum's spelling has one home, so a renamed value cannot leave a stale message behind.
- Config files are unaffected apart from the wording of the unknown-enum-value error.

## Alternatives considered

- **Hold a `u64` of milliseconds inside `ConfigDuration`.** This would cap durations at `u64::MAX` milliseconds instead of `Duration::MAX`, which narrows the grammar of ADR 0049 for no gain.
- **Checked `from_kib`/`from_mib` returning `Option`.** Every call site passes a literal, and a `u32` count makes overflow impossible without forcing callers to handle a `None` that cannot happen.
- **Keep the `SecretSource` trait as a test seam.** The maintainer decided that `AGENTS.md` stays strict: only the three ports are seams.
