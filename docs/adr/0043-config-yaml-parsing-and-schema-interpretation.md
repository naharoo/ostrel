# 0043. Config YAML parsing and schema interpretation

- Status: Accepted. Duration parsing superseded by [0049](0049-ostrel-duration-grammar.md). Mirrored Op Policy enums amended by [0054](0054-typed-config-values-and-config-on-proto.md). Secret resolution amended by [0056](0056-config-value-types-after-the-config-audit.md). Amended by [0580](0580-private-key-jwt-keys-are-an-inline-jwks-or-an-https-jwks-uri-and-exactly-one-of-them.md).
- Date: 2026-12-03

## Context

`ostrel-config` turns the cluster config file ([spec §7.4](../spec/07-configuration.md), example in [Appendix B](../spec/b-example-config.md)) into typed values. [Spec §4.2](../spec/04-repository-crates-build.md) names `serde` and `humantime-serde`, notes that `serde_yaml` is archived and asks for a maintained YAML crate to be chosen here. The schema requires unknown keys to be errors, humantime durations, IEC sizes and `*_env`/`*_file` secret references. Some [§7.4](../spec/07-configuration.md) defaults are written as "= another key", and the spec leaves several defaults and value formats open. This ADR records the crate choice and how the schema was read where the spec is silent or `[SD]`.

## Decision

### YAML crate: `serde-saphyr`

`ostrel-config` parses YAML with `serde-saphyr` 2.2 (MIT OR Apache-2.0), built with only its `deserialize` feature. Candidates as of 2026-12:

| Crate | Status | Parser | Notes |
|---|---|---|---|
| `serde_yaml` 0.9.34 | archived, marked deprecated | `unsafe-libyaml` | excluded by the spec |
| `serde_yml` 0.0.13 | declared unmaintained by its author; the last release is a deprecation shim | `libyml` | excluded |
| `serde_yaml_ng` 0.10.0 | last release May 2024 | `unsafe-libyaml` | serde_yaml fork, no recent maintenance |
| `serde_norway` 0.9.42 | last release Dec 2024 | `unsafe-libyaml-norway` | serde_yaml fork, no recent maintenance |
| `yaml_serde` 0.10.7 | maintained by the YAML organisation (Aug 2026) | `libyaml-rs` | serde_yaml API; was a reasonable second choice |
| `serde-saphyr` 2.2.0 | actively released (Dec 2026) | `granit-parser`, pure Rust | `unsafe` forbidden, fuzzed and panic-free on malformed input, YAML 1.2 test suite, line and column on errors, duplicate keys rejected by default, input budgets against alias bombs |

All candidates use serde for `deny_unknown_fields`, so the derive attribute behaves the same in each. Measured with `serde-saphyr`:

- On plain structs, unknown, missing and wrongly typed keys are rejected with the line and column of the key.
- With `#[serde(flatten)]` and internally tagged enums (`#[serde(tag = "…")]`), unknown keys are still rejected, but every error loses its location because serde buffers the content first.
- Errors raised with `serde::de::Error::custom` carry no location.

Parser options: YAML 1.2 booleans only (`yes`/`no`/`on`/`off` rejected), duplicate keys rejected, application tags (`!foo`) rejected, single document only. Error snippets are disabled, so an error never quotes the source line; that line might be an inline secret.

### Schema shape

- No `flatten` and no tagged enums, to keep error locations. Sections whose variants need different fields (`quotas` by `kind`, `crypto.payload_encryption` by `provider`, `backend` by `kind`) are flat structs. Which fields each variant requires is checked by structural validation, which can report every problem in one pass.
- A section with secrets is deserialized into a private struct that holds its raw `foo`, `foo_env` and `foo_file` keys, then converted. A conversion error is raised as an *invalid value*, so it keeps the location of the key that owns the section (for example `redis:`).
- Durations use `humantime-serde` (MIT OR Apache-2.0; last release 2022, a thin wrapper over the maintained `humantime` 2.4). Any humantime form is accepted, including combinations (`1h 30m`) and a bare `0`. YAML integers, negative values and strings without a unit are rejected.
- Sizes are a YAML integer (bytes) or a string `<digits><unit>` with unit `KiB`, `MiB`, `GiB` or `TiB`. Units are case-sensitive and must follow the digits directly. Spaces, fractions, SI units (`MB`), a bare `B`, quoted digit strings without a unit and values beyond `u64` are rejected.
- `host:port` values (binds, Sentinel nodes) are parsed when the file is loaded. IPv6 hosts must be bracketed, and port `0` is accepted.
- CEL expressions are kept as text (`CelExpression`); `ostrel config check` compiles them.
- Only what parsing itself must reject is rejected while loading. For example, `listeners: []` loads, and so does `backend.kind: redis` without a `redis` section. Rules that span fields or sections belong to structural validation.

### Secret references

- Each secret `foo` accepts exactly one of `foo_env` or `foo_file`. Both set, neither set when required, an empty variable name, an empty path and an inline `foo` are each a distinct error. An inline `foo` is reported as an inline secret, not as an unknown key.
- Secrets with references: `backend.redis.url` (required), `backend.redis.sentinel.password`, `control.session.cookie_key`, `auth.client.signing_keys` (required), `auth.control.ui.client_secret`, `crypto.payload_encryption.static.keys` (required) and `observability.otlp.headers`.
- `auth.client.clients[].methods.client_secret` takes exactly one of `hash` (inline, since a hash is not a secret), `hash_env` or `hash_file`.
- Resolution goes through `SecretSource`, a test seam over the process environment and the filesystem; `ProcessSecretSource` is the real implementation. An unset variable, a variable that is not UTF-8, an empty variable, an unreadable file and an empty file are errors; a secret is never empty. Values are returned byte for byte, so a trailing newline in a file is kept.
- A resolved `SecretValue` prints as `SecretValue(<redacted>)` and does not implement `Serialize`. No config type implements `Serialize`.

### Defaults the spec leaves open

| Key | Value chosen |
|---|---|
| `listeners[].serve_oauth` | `true` on `grpc` Listeners, `false` on `http` Listeners. The spec states only the `grpc` default |
| `listeners[].keepalive` | `interval` 20s, `timeout` 10s (taken from the deployment section) |
| `listeners[].http.max_body_bytes` | unset means `caps.max_request_bytes`, applied where it is read |
| `listeners[].http.cors.max_age` | optional, no default |
| `caps.max_attempt_timeout` | unset means `caps.max_timeout`, applied where it is read |
| `auth.client.audience` | unset means `cluster.name`, applied where it is read |
| `auth.client.token_endpoint` | unset means `issuer` + `/oauth2/token` |
| `auth.client`, `auth.user`, `auth.control` | each optional; absent leaves that surface unconfigured |
| `auth.*.issuers[].algorithms` | default `RS256, PS256, ES256, EdDSA`; accepted values are `RS256/384/512`, `PS256/384/512`, `ES256`, `ES384` and `EdDSA`. `none` and HMAC are not representable |
| `auth.*.issuers[].clock_skew`, `auth.client.federation[].clock_skew` | 30s |
| `auth.control.ui.scopes` | `[openid]` |
| `auth.control.ui.redirect_path` | `/ui/auth/callback` |
| `auth.control.roles.*` | optional; an absent role is held by nobody |
| `crypto.payload_encryption.aws_kms.region` | optional; absent means the AWS default region chain |
| `observability.otlp.protocol` | `grpc` |

### Cluster Op Policy defaults

`defaults.op_policy` is plain data (`OpPolicyDefaults`) whose fields are all optional, because a layer only contributes the fields it sets. An empty list means unset. Merging the layers and checking them against caps belong to the registry. Enum values are spelled as in `ostrel/options.proto` (`UNICAST`, `AT_LEAST_ONCE`, `TARGETED`, `FIRST_OK`, `FULL`, `NO_RESPONDERS`, `REJECT`); `*_UNSPECIFIED` and lowercase spellings are rejected. Keys the cluster layer cannot set are unknown keys here: `errors`, `idempotency.key_field` and `idempotency.key_header` (per op only), `authz` (set through `auth.authz`) and `quotas` (set through the top-level `quotas`). Because a foundation crate may not depend on another Ostrel crate, these enums mirror the protobuf enums rather than reuse them.

### Not loaded here

- The `auth.client.clients_files` globs are kept as strings. `parse_client_registry` parses one such file; expanding the globs and reading the files are left to client auth.
- `methods.private_key_jwt` accepts only `jwks_uri`. An inline JWKS is an unknown key until `private_key_jwt` is implemented.

## Consequences

- Every load error has a line and column, except errors with no surrounding mapping (such as an empty document). Errors never echo secret-bearing source lines.
- A secret-holding section has two types: its public config type and a private raw-keys type.
- Structural validation must cover the variant-specific fields of flat sections (quota kinds, key providers, backend kinds) and the "required if" rules (`control.public_url`, the `redis` section, at least one Listener).
- A YAML crate whose errors carry locations through `flatten` or tagged enums would allow tighter types; until then the schema avoids both.

## Alternatives considered

- `yaml_serde`: maintained and keeps the familiar serde_yaml API. `serde-saphyr` was preferred because it forbids `unsafe`, is fuzzed for panic-freedom on malformed input, exposes structured error locations and has the strict-boolean, tag and duplicate-key controls the schema uses. `yaml_serde`'s behaviour on those points was not evaluated in depth.
- `#[serde(flatten)]` for `*_env`/`*_file` pairs: drops error locations, as measured above.
- Trimming a trailing newline from secret files: helpful for hand-written files, but it silently changes binary secrets. Consumers that parse text (URLs, JSON) can trim.
