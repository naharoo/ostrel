# 0049. Ostrel duration grammar

- Status: Proposed. Supersedes the duration part of [0043](0043-config-yaml-parsing-and-schema-interpretation.md). Amended by [0056](0056-config-value-types-after-the-config-audit.md): `ConfigDuration`
- Date: 2026-12-03

## Context

[ADR 0043](0043-config-yaml-parsing-and-schema-interpretation.md) parsed config durations with `humantime-serde`, describing it as a thin wrapper over the maintained `humantime`. RUSTSEC-2026-0542 now flags `humantime` as unmaintained, so that reason no longer holds. Durations appear in three places that must agree: the cluster config file ([spec §7.4](../spec/07-configuration.md), [Appendix B](../spec/b-example-config.md)), contract options such as `timeout: "30s"` ([spec §8](../spec/08-contracts-idl.md)), which the registry parses, and the `Ostrel-Timeout` and `Ostrel-Wait-For-Responder` HTTP headers ([spec §24](../spec/24-edge-http.md)). humantime's grammar is large (long unit names such as `sec` and `minutes`, `ns` and `us`, weeks, months of 30.44 days, years of 365.25 days, spaces between components) and the spec never asked for most of it.

Every duration the spec and [Appendix B](../spec/b-example-config.md) write is a single `<digits><unit>` with unit `ms`, `s`, `m`, `h` or `d`: `10ms`, `200ms`, `2s`, `30s`, `60s`, `5m`, `15m`, `45m`, `1h`, `4h`, `8h`, `24h`, `7d`.

## Decision

The maintainer decided to drop `humantime` and `humantime-serde` from the workspace and parse durations with Ostrel's own grammar, owned by `ostrel-config` (`parse_duration`, `DurationError`) and used by config loading and the registry alike.

```
duration  = component { component }
component = digit { digit } unit
unit      = "d" | "h" | "m" | "s" | "ms"
```

- `d` is 24 hours, `h` 60 minutes, `m` 60 seconds, `s` one second, `ms` one millisecond. Units are case-sensitive.
- Components appear from the largest unit to the smallest, each unit at most once: `1h30m` and `2m500ms` are accepted; `30m1h` is `UnitOutOfOrder` and `1s1s` is `DuplicateUnit`.
- Nothing may stand between, before or after components: whitespace (`1h 30m`, ` 5s`, `5 s`), signs (`-5s`, `+5s`), fractions (`1.5s`), digit separators (`1_000ms`) and non-ASCII letters (`5µs`) are `UnexpectedCharacter`.
- A number needs a unit: `30` and a bare `0` are `MissingUnit`; zero is written `0s`. A unit needs a number: `s` is `MissingNumber`.
- Any other run of letters is `UnknownUnit`, naming the run: `us`, `ns`, `w`, `y`, `min`, `sec`, `5sx`.
- Leading zeros are accepted (`05s`); they cannot be misread in a grammar without octal or fractions.
- Each count is a `u64`. A count that does not fit, a component beyond `u64::MAX` seconds, or a sum beyond `Duration::MAX` is `Overflow`; nothing saturates.
- The empty string is `Empty`.
- Non-canonical spellings such as `60s` or `1500ms` stay valid; the spec uses `60s`.
- In config, a duration must be a YAML string; a YAML integer is rejected as before. The error message says `expected a duration` followed by the reason, and keeps the key's location.

`format_duration` writes a `Duration` back in the grammar's canonical form, for messages such as registry cap violations: every non-zero component from `d` down to `ms` with nothing between them (`1h30m`, `1s500ms`, `7d`), and `0s` for zero. Parsing the canonical form gives back the same `Duration`, for every whole number of milliseconds up to `Duration::MAX`. A `Duration` with a sub-millisecond part is refused with `DurationFormatError::SubMillisecond` rather than truncated, because a message showing a rounded cap would misstate it. Durations parsed from config or contracts always have millisecond precision.

## Consequences

- One grammar, with one home, for config, contract options and duration headers; no unmaintained dependency.
- Config files that used humantime-only forms stop loading with an error naming the form: spaced components (`1h 30m`), long unit names (`30sec`, `5min`, `2hours`), `us`/`ns`, weeks, months, years and a bare `0`. [Appendix B](../spec/b-example-config.md) and every spec example are unaffected.
- The edge listeners parse duration headers with `parse_duration` too; a header like `Ostrel-Timeout: 1.5s` is rejected rather than rounded.
- Sub-millisecond durations cannot be written. Nothing in the spec needs them; adding `us` later is backward compatible.

## Alternatives considered

- `jiff`'s friendly duration format: maintained, but a large dependency for one string format, and its grammar is broader than the spec needs, which is what made humantime a liability.
- Keeping `humantime` with a `deny.toml` ignore: rejected by the maintainer; it postpones the problem and keeps an over-broad grammar.
- Allowing whitespace between components, as humantime did: nothing in the spec writes it, and a strict grammar keeps header and contract values unambiguous.
