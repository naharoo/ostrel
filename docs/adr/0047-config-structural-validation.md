# 0047. Config structural validation

- Status: Accepted. Amended by [0054](0054-typed-config-values-and-config-on-proto.md): op globs and group names are checked at parse time; [0201](0201-a-client-auth-listener-without-an-auth-client-section-is-a-structural-violation.md): a client-auth Listener needs `auth.client`; [0261](0261-a-listener-that-takes-no-client-auth-and-no-user-auth-is-a-structural-violation.md): a Listener that takes no client auth must accept user auth
- Date: 2026-12-03

## Context

`ostrel config check` ([spec §7.4](../spec/07-configuration.md)) validates the schema, unique listener names and binds, CEL compilation, secret references, `heartbeat_interval ≤ lease_ttl / 3`, defaults within caps, that every `expose` label of `defaults.op_policy` is served by a listener, glob syntax, quota definitions and crypto consistency. Parsing ([ADR 0043](0043-config-yaml-parsing-and-schema-interpretation.md)) rejects only what a single key's type rejects, and leaves the rules that span fields or sections to **structural validation** in `ostrel-config`. The spec names those checks but not the glob syntax, what counts as a duplicate bind, or which zero values are meaningless. This ADR records how they are read.

## Decision

### Shape

- `ClusterConfig::validate(&self) -> Result<(), ConfigViolations>` runs every structural rule without I/O and returns **all** violations in file order, never only the first. A `Violation` holds the config key path it concerns (`listeners[1].bind`, `crypto.payload_encryption.aws_kms.tenant_keys.acme`) and a typed `ViolationKind`. A required or forbidden key names the `Condition` that makes it so (`Required { when: BackendKindIs(Redis) }`).
- A parse error (`ParseError`, with a line and column) and violations (`ConfigViolations`, with key paths) are distinct types; violations need a parsed config, so they appear only once the file parses.
- `load_cluster_config` reads, parses **and** validates, returning `LoadError::Violations` when the file breaks structural rules. Every caller needs a valid config, so the safe composition is the default. `ClusterConfig::from_yaml` and `validate` stay public so `ostrel config check` can add the checks that need other crates or I/O (CEL compilation, secret resolution) and report them together.

### Not checked here

- CEL compilation and type-checking: `ostrel config check` compiles through `ostrel-auth`.
- Secret resolution: I/O; `ClusterConfig::secret_references` lists what to resolve.
- `defaults.op_policy` against `caps`, and the internal consistency of Op Policy fields (for example `attempt_timeout ≤ timeout`, `collect.quorum` only with `QUORUM`): the registry owns Op Policy resolution and caps.
- The group name format of `groups.overrides[].group`: its rule lives with the identifier newtypes, which this foundation crate cannot depend on. Only an empty group is rejected here.
- `auth.client.clients_files`: filesystem globs, expanded and read by client auth.

### Op glob syntax

An **op glob** is non-empty and uses only ASCII letters, digits, `_`, `.`, `/` and `*`, with at most one `/` and no `**`. `*` matches any run of characters, including none, `.` and `/`; every other character matches itself case-sensitively. So `acme.*` covers every op of every `acme.` package and `acme.reports.v1.Reports/*` every method of one service. `**` is rejected rather than treated as `*` so that nobody relies on a path-glob meaning it does not have. `OpGlob` parses and matches; schema fields keep the raw strings so that loading is unchanged.

### Binds

Uniqueness covers every address the node binds: each listener, `control.bind` and `ops.bind`. Two binds overlap when their ports are equal and non-zero and either host is unspecified (`0.0.0.0`, `[::]`, which overlap each other on dual-stack hosts) or the hosts are equal ignoring ASCII case. Port 0 asks the OS for a free port and never overlaps. Host names are not resolved.

### Required, forbidden and positive values the spec leaves open

| Rule | Choice |
|---|---|
| Listeners | At least one. Names non-empty and unique. `expose` non-empty with non-empty labels. `http` only on `http` listeners. `cors.allowed_origins` non-empty when `cors` is present. `trusted_proxies` entries are parsed as `Cidr` values when the file is read (amended by [ADR 0063](0063-oauth-routes-on-data-listeners.md)), so a malformed one is a parse error, not a violation |
| Backend | `redis` required with `kind: redis` and forbidden with `kind: memory`. `sentinel` required in `sentinel` mode and forbidden in `standalone`; `master_name` and `nodes` non-empty. `tls.ca_file` and `tls.insecure_skip_verify` only with `tls.enabled` |
| `control.public_url` | Required when `control.ui.enabled`. When set (UI on or off) it is an absolute `http://` or `https://` URL with a host and no whitespace. `https` is not enforced so that local development works |
| `heartbeat_interval ≤ lease_ttl / 3` | Checked exactly as `3 × heartbeat_interval ≤ lease_ttl`, with no rounding; an interval too large to triple is a violation |
| Quotas | Names non-empty and unique; `ops` non-empty valid op globs. `rate` requires `rate_per_second` (finite, > 0) and `burst` (≥ 1) and forbids `max_in_flight`; `concurrency` requires `max_in_flight` (≥ 1) and forbids `rate_per_second` and `burst`. `burst` has no default |
| Groups | `ops` non-empty valid op globs; `group` non-empty; `group_max_in_flight` ≥ 1 |
| Crypto | The section of the chosen `provider` is required and the other provider's section forbidden (`none` forbids both). `tenant_keys` is forbidden with `dek_scope: cluster`. `key_id`, a set `region` and every tenant key id are non-empty. The tenant `""` may have a key: it is the tenant of calls without one |
| Must be positive | `responders.lease_ttl`, `heartbeat_interval`, `max_registrations_per_session`; listener `max_connections`, `max_concurrent_streams_per_connection`, `keepalive.interval`, `keepalive.timeout`, `http.sse_keepalive_interval`, `http.max_body_bytes`; `backend.redis.pool_size`, `pubsub_connections`, `command_timeout`; `crypto.payload_encryption.dek_rotation.*` and `dek_cache.*`; the housekeeping intervals and batches (`reaper_*`, `sweep_*`, `poll_interval`, `contracts_poll_interval`, `wait_recheck_interval`, `invoke_keepalive_interval`) |
| May be zero | `housekeeping.dispatch_grace`, `claim_grace`, `stop_grace` and `listeners[].http.max_sync_wait` (zero converts every sync request to async) |
| `defaults.op_policy.expose` | Each configured label is non-empty and served by some listener. When unset, the built-in `["internal"]` is not checked: a cluster without an `internal` listener is valid if every op sets `expose` itself, and the registry's servability rule rejects the rest |
| Auth | Federation names, client ids and the issuer names of `auth.user` and `auth.control` are non-empty and unique; `clients[].methods.federation` entries name a federation entry; `auth.control.ui.issuer` and `auth.control.cli.issuer` name a Control auth issuer |
| Observability and metadata | `observability.otlp.endpoint` is an absolute http(s) URL; `sample_ratio` is in `[0, 1]`. `metadata.allowed_prefixes` entries are non-empty and lowercase |
| `cluster.name` | Non-empty |

## Consequences

- A config that loads is free of every structural violation; consumers do not re-check these rules.
- `ostrel config check` composes parse, `validate`, CEL compilation and secret resolution, and can print everything wrong with a file in one run.
- Schema fields that hold op globs stay `Vec<String>`; consumers that match ops parse them with `OpGlob` (which cannot fail on a loaded config). Typing those fields as `OpGlob` at parse time would move glob errors to load errors with a line and column.

## Alternatives considered

- Validating inside `from_yaml`: rejected; it would mix located parse errors with key-path violations and stop at the first.
- A first-error `Result`: rejected; `config check` must report every problem in one pass.
- A path-style glob (`*` within a segment, `**` across): the spec's examples (`acme.*` covering `acme.orders.v1.Orders/Create`) need `*` to cross `.` and `/`.
