# Ostrel configuration reference

The complete key reference of the cluster config file (`ostrel.yaml`), distilled from the specification and checked against the config schema of the release the skill was written for. For the normative text fetch `docs/spec/07-configuration.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [Rules of the file](#rules-of-the-file)
- [cluster](#cluster) · [node](#node) · [backend](#backend) · [listeners](#listeners) · [control](#control) · [ops](#ops)
- [responders](#responders) · [defaults](#defaults) · [caps](#caps) · [groups](#groups) · [tenancy](#tenancy) · [metadata](#metadata)
- [auth](#auth): [auth.client](#authclient), [auth.user](#authuser), [auth.control](#authcontrol), [auth.authz](#authauthz), [auth.cel](#authcel), [auth.token_cache](#authtoken_cache)
- [registry](#registry) · [quotas](#quotas) · [crypto](#crypto) · [observability](#observability) · [audit](#audit) · [housekeeping](#housekeeping) · [sdk](#sdk)
- [What `config check` validates](#what-config-check-validates)
- [Policy resolution and caps](#policy-resolution-and-caps)
- [Full annotated example](#full-annotated-example)

## Rules of the file

- **Sources**: built-in defaults, then the YAML file, read **once at startup**; every change is a rolling restart. Logging is not in the YAML: the global CLI flags `--log-format json|text` (default `json`) and `--log-level` set it, and `--config` defaults to `/etc/ostrel/ostrel.yaml`. Contracts (registry) are live; call-time options only tighten; Responder settings only narrow.
- **Unknown keys are an error.**
- **Secrets**: for every secret field `foo` the config accepts exactly one of `foo_env` (name of an environment variable) or `foo_file` (a path), never the value. `config check` rejects keys that look like inline secrets where a reference is expected. Secret fields: `backend.redis.url`, `backend.redis.shards[].url`, `backend.redis.shards[].sentinel.password`, `backend.redis.shards[].tls.client_cert.key`, `backend.redis.sentinel.password`, `backend.redis.tls.client_cert.key`, `backend.postgres.url`, `backend.postgres.notifications.url`, `backend.postgres.tls.client_cert.key`, `control.session.cookie_key`, `auth.client.signing_keys`, `auth.client.clients[].methods.client_secret.hash` (a hash is not a secret and may be inline), `auth.control.ui.client_secret`, `crypto.payload_encryption.static.keys`, `observability.otlp.headers`.
- **Durations**: strings of `<digits><unit>` components, units `d`, `h`, `m`, `s`, `ms` from largest to smallest, each at most once, nothing between: `30s`, `15m`, `4h`, `1h30m`, `250ms`. Signs, fractions, spaces and a bare number are rejected.
- **Sizes**: `1MiB` style IEC strings, or integers (bytes).
- **Effective config**: `ostrel ctl config get` (admin) prints the effective config with every default applied and its hash (`sha256:` of the canonical rendering, which also covers the loaded clients). A version that adds a key with a default changes the hash of an unchanged file, so across a rolling upgrade the hash tells the same config at the same version and no more.
- A section the schema accepts that no code reads yet is reported by `config check` as a warning with rule code `SECTION_INERT`; the release this skill was written for has none.

Tables below: *Default* "required" means the key must be set; "unset" means absent unless you set it. `(secret)` marks a `*_env` / `*_file` reference.

## cluster

| Key | Type | Default | Meaning |
|---|---|---|---|
| `cluster.name` | string | required | Cluster name; appears in tokens (default `aud`), metrics and the UI. |

## node

Graceful drain of one node.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `node.drain_timeout` | duration | `30s` | How long a draining node moves connections, Sessions and Callers elsewhere. The platform's termination grace must cover this + the larger of 5 s and `shutdown_grace` + `ready_grace` + any pre-stop wait. |
| `node.stream_drain_grace` | duration | `5s` | Flush time before streaming calls on the draining node end `STREAM_INTERRUPTED`; must be less than `drain_timeout`. |
| `node.shutdown_grace` | duration | `5s` | After `drain_timeout`, how long the cut connections, the housekeeping stop, the giving up of the node's lease and the ops port stop are waited for; must be > 0. The whole shutdown ends no later than `drain_timeout` plus this. |
| `node.admission_queue_bound` | int | `8192` | How many admissions a node holds waiting for a place under `admission_max_in_flight`; the next one is refused at once with `UNAVAILABLE/ADMISSION_QUEUE_FULL`, before any Backend command. At least 1. |
| `node.admission_max_in_flight` | int | `128` | How many admission tries of a node are in flight to the Backend, retries and backoff included; on Postgres keep it under `backend.postgres.pool_size`, since it does not divide the shared connections or count the follow-up commands of admitted calls; a Redis connection carries many commands at once, so `backend.redis.pool_size` is no bound on it. The rest wait in the queue in arrival order; one whose call deadline passes while it waits is refused with `UNAVAILABLE/ADMISSION_DEADLINE_PASSED`. Renewals, completions and claims are not queued or counted. At least 1. |
| `node.ready_grace` | duration | `0s` | After the node marks itself not ready, how long it goes on accepting connections, so a Service or load balancer that withdraws it later does not send connections to a node that refuses them. `0s` stops accepting at once. The in-process equivalent of a pre-stop wait, for platforms with no pre-stop hook (ECS, systemd); `drain_timeout` begins when it ends. |

## backend

| Key | Type | Default | Meaning |
|---|---|---|---|
| `backend.kind` | `memory` \| `redis` \| `postgres` | required | `memory`: private to the process, exactly one replica, state lost on restart (the node warns at start and every 10 minutes). `redis`: shared state for N replicas (Redis OSS 7.0+ or Valkey 7.2+). `postgres`: shared state for N replicas (PostgreSQL 15 or later, one primary). |
| `backend.redis.url_env` / `url_file` | secret | required for `redis` | `redis[s]://user:pass@host:port/db` (also `valkey[s]://`). TLS is on when `tls.enabled` or the scheme is `rediss://` / `valkeys://`. |
| `backend.redis.shards` | list of entries: `url_env` / `url_file`, and optionally `mode`, `sentinel`, `tls`, `pool_size` | unset | Instead of the `url_*` key: one Redis or Valkey per shard, in the order of the list (1 to 1024 entries, no two alike). Calls are spread over the shards by their slot; a list of one entry without options is the same as `url_*`. The order is the shard index: do not reorder or extend a list that holds data. An entry may set what identifies and connects to its own server: `mode`/`sentinel` (so each shard can follow its own Sentinel master; two shards are one keyspace and refused when they follow the same master name on sentinels that share a node, as shards that inherit one `sentinel` section do; the same master name on sentinels that share none is two shards, and two spellings of one sentinel host are not told apart. A standalone shard cannot sit under a `sentinel` section it inherits: leave the section standalone and let each Sentinel shard set its own `mode: sentinel` and `sentinel`), `tls`, `pool_size`; a section set on an entry replaces the section's whole. `command_timeout`, `key_prefix` and `pubsub_connections` are shared by every shard and `config check` refuses them on an entry, naming the key. Secrets of an entry are `backend.redis.shards[i].sentinel.password` and `backend.redis.shards[i].tls.client_cert.key`. |
| `backend.redis.mode` | `standalone` \| `sentinel` | `standalone` | `sentinel` finds the primary through the Sentinels. Redis Cluster is not supported. |
| `backend.redis.sentinel.master_name` | string | required in `sentinel` mode | The Sentinel-monitored primary's name. |
| `backend.redis.sentinel.nodes` | list of `host:port` | required in `sentinel` mode | Sentinel addresses. |
| `backend.redis.sentinel.password_env` / `password_file` | secret | unset | Password for the Sentinels. |
| (sentinel mode: URL and TLS) | | | TLS in sentinel mode secures the connections to the Sentinels and to the primary they name alike (same trust, same client certificate; TLS on only one of them is not supported). `backend.redis.url`'s host is ignored in sentinel mode, while its user, password and database apply to the primary. |
| `backend.redis.tls.enabled` | bool | `false` | Use TLS to Redis. |
| `backend.redis.tls.ca_file` | path | unset | CA bundle that verifies Redis's certificate. |
| `backend.redis.tls.client_cert.cert_file` | path | unset | Certificate chain the node presents to Redis (client certificate). |
| `backend.redis.tls.client_cert.key_env` / `key_file` | secret | required when `client_cert` is set | The private key of that certificate. |
| `backend.redis.tls.insecure_skip_verify` | bool | `false` | Skip verification of Redis's certificate. Never in production. |
| `backend.redis.key_prefix` | string | `ostrel:` | Prefix of every Redis key (and the ACL pattern: `~PREFIX* &PREFIX*`). |
| `backend.redis.pool_size` | int | `4` | Multiplexed command connections per node. |
| `backend.redis.pubsub_connections` | int | `1` | Notification (pub/sub) connections per node. |
| `backend.redis.command_timeout` | duration | `2s` | A command is given up after this (up to twice it when the connection must be re-established first); a node's retry budget for Backend calls is 3 tries, capped by the call deadline (an admission whose policy retries `UNAVAILABLE` keeps retrying as its retry rule allows). `responders.heartbeat_interval` should be greater than it (`config check` warns `HEARTBEAT_NOT_ABOVE_COMMAND_TIMEOUT`). |
| `backend.postgres.url_env` / `url_file` | secret | required for `postgres` | `postgres[ql]://user:pass@host:port/db`; several hosts and `target_session_attrs=read-write` are allowed, so a connection lands on the primary across a failover. A URL `connect_timeout` is overridden: `command_timeout` bounds the connect; the keepalive parameters a URL sets are kept. |
| `backend.postgres.schema` | string | `ostrel` | One schema for each deployment, a plain identifier; every object the adapter creates lives in it. One database can host several deployments. |
| `backend.postgres.pool_size` | int | `16` | Command connections per node. |
| `backend.postgres.command_timeout` | duration | `2s` | The `SET LOCAL statement_timeout` of each transaction; every node of a deployment must share the value, and a rollout that changes it must not run mixed (a sweep keeps claims, admit answers and Dedup Records for twice its own node's value past their time). Twice it is the node's own bound on a command the server never answers, and a command timeout for each read and one more (up to 33) on reads made together in one transaction (the connection is dropped and the command fails). The retry budget is 3 tries, capped by the call deadline (an admission whose policy retries `UNAVAILABLE` keeps retrying as its retry rule allows). The `HEARTBEAT_NOT_ABOVE_COMMAND_TIMEOUT` warning covers it too. |
| `backend.postgres.tls.enabled` | bool | `false` | Use TLS to Postgres. TLS is asked for only by `enabled` or a URL `sslmode` of `require`, `verify-ca` or `verify-full`; an `sslmode` of `prefer` or `allow` with `enabled` unset is refused, so a refused handshake never falls back to plaintext. |
| `backend.postgres.tls.ca_file` | path | unset | CA bundle that verifies Postgres's certificate, instead of the system roots. Requires `tls.enabled: true` (`config check` refuses it otherwise, even when the URL's `sslmode` asks for TLS). |
| `backend.postgres.tls.client_cert.cert_file` | path | unset | Certificate chain the node presents to Postgres (client certificate). Requires `tls.enabled: true`. |
| `backend.postgres.tls.client_cert.key_env` / `key_file` | secret | required when `client_cert` is set | The private key of that certificate. |
| `backend.postgres.tls.insecure_skip_verify` | bool | `false` | Skip verification of Postgres's certificate. Never in production. Requires `tls.enabled: true`; refused beside a URL `sslmode` of `verify-ca` or `verify-full`, which promises verification. |
| `backend.postgres.notifications.enabled` | bool | `true` | `false` is polling-only: no `LISTEN`, the adapter reports `notifications: false`, and every waiting party polls at `housekeeping.poll_interval` (set it to about 100 ms then). |
| `backend.postgres.notifications.url_env` / `url_file` | secret | unset | A direct URL for the `LISTEN` connections alone: a pooled main URL with a direct listen URL keeps notifications on behind a transaction pooler. Setting it while `enabled: false` is refused. |
| `backend.postgres.notifications.connections` | int | `1` | `LISTEN` connections per node, 1 to 16. Setting it while `enabled: false` is refused. |

Operational requirements (not config). Redis: `maxmemory-policy noeviction`, AOF `appendfsync everysec` recommended, ACL as in `deployment.md`. A node connected to a Redis whose policy it can read refuses to start on another policy. Postgres: PostgreSQL 15 or later (a node refuses an older server, naming the version), a serving role that owns the deployment's schema and holds nothing on the database, and — behind a transaction pooler (PgBouncer 1.21+ in transaction mode with `max_prepared_statements` above zero, which is required: the adapter prepares each function once per connection) — notifications off or a direct listen URL; `deployment.md` has the details.

## listeners

A list; at least one data listener; names unique; binds unique. Each entry:

| Key | Type | Default | Meaning |
|---|---|---|---|
| `name` | string | required | Unique name. |
| `kind` | `grpc` \| `http` | required | gRPC edge for SDKs (all patterns), or HTTP+SSE edge (request-response, Broadcast, request-stream over SSE; Caller-streaming patterns refused `PATTERN_UNSUPPORTED`). |
| `bind` | `host:port` | required | e.g. `0.0.0.0:7700`. |
| `tls.cert_file`, `tls.key_file` | paths | unset (plaintext) | Data listeners only (the control and ops ports have no TLS). Terminate TLS here (ALPN h2 and http/1.1, no client certificate asked). Both files are reread every 5 s; new material serves new connections, an unusable pair is warned about and the old stays. Omit where a mesh or ingress terminates TLS. |
| `expose` | list of labels | `[internal]` | Visibility labels this listener serves; an op's `expose` meets it. Every `expose` label of `defaults.op_policy` must be served by some listener. |
| `require_client_auth` | bool | `true` | Needs the `auth.client` section when true. |
| `accept_user_auth` | bool | `true` | Off: a call carrying a user token is `REJECTED/UNAUTHENTICATED` (`USER_AUTH_NOT_ACCEPTED`). Off together with `require_client_auth: false` is refused (nothing could authenticate); on together with `require_client_auth: false` is refused where `auth.user` names no issuer. |
| `serve_oauth` | bool | `true` for `grpc`, `false` for `http` | Serve `/oauth2/token` and `/.well-known/*` on this port. |
| `max_connections` | int | `10000` | A connection past it is closed as accepted; a connection holds its place only until its first request arrives (30 s after its handshake or accept). |
| `max_concurrent_streams_per_connection` | int | `1000` | gRPC: streams one connection may have open. |
| `max_streams_per_user` | int | `64` | gRPC only: `Invoke`/`Attach` streams one user may hold on this listener of one node; the next is `RESOURCE_EXHAUSTED`. |
| `keepalive.interval` | duration | `20s` | HTTP/2 PING interval; also bounds how long an HTTP/1.1 connection waits for its next request and for a request's headers (with `timeout`). |
| `keepalive.timeout` | duration | `10s` | PING timeout. |
| `max_message_bytes` | size | `32MiB` | gRPC only: largest message; must be at least the larger of `caps.max_request_bytes` and `caps.max_response_bytes` plus framing and the metadata bound. |
| `trusted_proxies` | list of CIDR | `[]` | Proxies whose `X-Forwarded-For` names the client (audit, logs, the token endpoint's per-IP limit). |
| `http.sse_keepalive_interval` | duration | `15s` | `http` only. |
| `http.max_sync_wait` | duration | `1m` | `http` only: a synchronous request waiting longer is answered `202 Accepted` with a `Location`. |
| `http.max_body_bytes` | size | `caps.max_request_bytes` | `http` only. |
| `http.max_event_streams_per_user` | int | `16` | `http` only: event streams one user (else one client, else one connection address) may hold on this listener of one node; the next is 429 `THROTTLED`. |
| `http.body_read_timeout` | duration | `1m` | `http` only: longest a request body may take to arrive; past it the request is 400. |
| `http.cors.allowed_origins` | list of strings | CORS disabled | `http` only: a `cors` block answers browser preflights without authentication. |
| `http.cors.max_age` | duration | unset | Preflight cache. |

## control

The control port: Admin API, UI at `/ui/`, MCP at `/mcp`. Also serves the token endpoint.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `control.bind` | `host:port` | `0.0.0.0:7790` | Internal only. The control port has no `tls` key: it is always plaintext, so keep it network-internal or behind a TLS-terminating proxy. |
| `control.public_url` | url | unset | Address people reach the control port at (OIDC redirect base, MCP resource metadata). Required when the UI is enabled; must be https unless the host is loopback. Also the only `Host` `/mcp` answers (plus loopback names of its port). |
| `control.ui.enabled` | bool | `true` | A node that asks a token of its control port and serves the UI requires `public_url`, `session.cookie_key_*` and `auth.control.ui`; `config check` refuses without them. Set `false` to need none. |
| `control.mcp.enabled` | bool | `true` | Serve MCP over Streamable HTTP. |
| `control.mcp.allow_writes` | bool | `false` | Offer `cancel_call` (operators only). Payloads and contract pushes are never offered. |
| `control.session.cookie_key_env` / `cookie_key_file` | secret | unset | Key sealing the UI session cookie, at least 32 random bytes (for example `openssl rand -base64 48`). Shared by all nodes. Changing it ends every session. |
| `control.session.ttl` | duration | `8h` | UI session lifetime. |
| `control.trusted_proxies` | list of CIDR | `[]` | Proxies whose `X-Forwarded-For` names the client of a control port request (audit `ip`, refusal log, refused-credentials limit). |

## ops

| Key | Type | Default | Meaning |
|---|---|---|---|
| `ops.bind` | `host:port` | `0.0.0.0:9090` | `/livez`, `/readyz`, `/metrics`, `/prestop`. Internal only; always plaintext (no `tls` key). |

## responders

| Key | Type | Default | Meaning |
|---|---|---|---|
| `responders.lease_ttl` | duration | `30s` | Registration lease. |
| `responders.heartbeat_interval` | duration | `10s` | Must be at most `lease_ttl / 3`; should exceed the Backend's `command_timeout` (`backend.redis.command_timeout` or `backend.postgres.command_timeout`). A Responder's result refused as retryable is redelivered at its next heartbeat. |
| `responders.max_registrations_per_session` | int | `64` | |

## defaults

`defaults.op_policy` sets the cluster layer of every op's policy. Every field is optional and merges under the service and op layers of the contract (see [Policy resolution](#policy-resolution-and-caps)). Per-op-only fields (`errors`, `idempotency.key_field`, `idempotency.key_header`), `authz` (use `auth.authz`) and `quotas` (use the top-level `quotas`) are unknown keys here. Enum values are spelled like the contract's protobuf enums. Semantics of each field are those of the contract's `ostrel.op` option (the companion skill `ostrel-clients` covers them).

| Key | Type | Meaning |
|---|---|---|
| `defaults.op_policy.dispatch` | enum | Dispatch mode (unicast/broadcast style). |
| `defaults.op_policy.delivery` | enum | Delivery guarantee (at-most-once / at-least-once). |
| `defaults.op_policy.timeout` | duration | Call deadline. |
| `defaults.op_policy.attempt_timeout` | duration | Deadline of one attempt (unset: bounded by `timeout`). |
| `defaults.op_policy.wait_for_responder` | duration | How long a call waits for a live registration before `NO_RESPONDERS`. |
| `defaults.op_policy.idempotency.window` | duration | Dedup window. |
| `defaults.op_policy.idempotency.scope` | CEL string | Dedup scope expression. |
| `defaults.op_policy.idempotency.max_cached_result_bytes` | size | Largest result cached for dedup. |
| `defaults.op_policy.retry.max_attempts` | int | Attempts, including the first. |
| `defaults.op_policy.retry.backoff.initial` / `multiplier` / `max` / `jitter` | duration / float / duration / enum | Retry backoff. |
| `defaults.op_policy.retry.retry_on` | list of enum | Outcomes that trigger a retry. |
| `defaults.op_policy.retry.prefer_different_responder` | bool | |
| `defaults.op_policy.max_redeliveries` | int | |
| `defaults.op_policy.expose` | list | Visibility labels of the op; empty means unset. |
| `defaults.op_policy.group_selection.mode` | enum | |
| `defaults.op_policy.group_selection.preferred` | list of group names | Empty means unset. |
| `defaults.op_policy.group_selection.target` | CEL string | |
| `defaults.op_policy.group_selection.prefer_instance_labels` | map | Instance labels a unicast call prefers its claiming registration to carry. |
| `defaults.op_policy.group_selection.prefer_instance_wait` | duration | How long a registration without them is kept from the call. |
| `defaults.op_policy.collect.policy` | enum | Broadcast collect policy. |
| `defaults.op_policy.collect.quorum` | int | |
| `defaults.op_policy.stream.window_items` / `window_bytes` / `max_item_bytes` / `max_items` / `idle_timeout` / `validate_items` | int / size / size / int / duration / bool | Streaming flow-control and limits. |
| `defaults.op_policy.progress_interval` | duration | |
| `defaults.op_policy.max_request_bytes` / `max_response_bytes` | size | |
| `defaults.op_policy.group_max_in_flight` | int | Per-group concurrency; override per group under [`groups`](#groups). |
| `defaults.op_policy.result_retention` | duration | How long results are kept (drives Backend memory). |
| `defaults.op_policy.encrypt_payloads` | bool | Needs `crypto.payload_encryption.provider` other than `none`. |
| `defaults.op_policy.inspectable` | bool | Lets an admin reveal payloads in the UI. |
| `defaults.op_policy.log_payloads` | bool | Logs payloads at DEBUG only (writes exchanged data into logs). |
| `defaults.op_policy.json_unknown_fields` | enum | HTTP edge JSON transcoding behaviour. |
| `defaults.op_policy.forward_token` | bool | |

`config check` fails if `defaults.op_policy` itself exceeds a cap.

## caps

Hard upper bounds. An op whose resolved value exceeds a cap is rejected at contract push/check (never silently clamped). If a cap is lowered after contracts were registered, affected ops are marked INVALID at startup: calls are `REJECTED/POLICY_INVALID`, logged at ERROR, `ostrel_registry_invalid_ops` gauge, readiness unaffected.

| Key | Type | Default |
|---|---|---|
| `caps.max_timeout` | duration | `4h` |
| `caps.max_attempt_timeout` | duration | `caps.max_timeout` |
| `caps.max_wait_for_responder` | duration | `1h` |
| `caps.max_retry_attempts` | int | `10` |
| `caps.max_redeliveries` | int | `10` |
| `caps.max_request_bytes` | size | `16MiB` |
| `caps.max_response_bytes` | size | `16MiB` |
| `caps.max_cached_result_bytes` | size | `4MiB` |
| `caps.max_dedup_window` | duration | `7d` |
| `caps.max_result_retention` | duration | `24h` |
| `caps.max_stream_window_items` | int | `4096` |
| `caps.max_stream_window_bytes` | size | `64MiB` |
| `caps.max_item_bytes` | size | `16MiB` |
| `caps.max_idle_timeout` | duration | `24h` |
| `caps.max_capacity_per_session` | int | `1024` |
| `caps.max_group_max_in_flight` | int | unset: no cap (once set, an unlimited `group_max_in_flight` exceeds it) |

Caps also bound unset values: an unset `attempt_timeout` is bounded by the op's `timeout`, checked against `max_attempt_timeout`.

## groups

| Key | Type | Default | Meaning |
|---|---|---|---|
| `groups.overrides[].ops` | list of op globs | required | Glob over op ids, e.g. `acme.orders.v1.*`. |
| `groups.overrides[].group` | string | required | Group name. |
| `groups.overrides[].group_max_in_flight` | int | required | Per-group concurrency, a deployment fact; applied after the contract layers. |

## tenancy

| Key | Type | Default | Meaning |
|---|---|---|---|
| `tenancy.tenant` | CEL string | `has(user.tenant) ? user.tenant : ("tenant" in client.labels ? client.labels["tenant"] : "")` | Derives the tenant of a call from `client` and `user`. |

## metadata

Custom Caller-to-Responder metadata.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `metadata.allowed_prefixes` | list of strings | `["x-ostrel-meta-"]` | Lowercase; applies to gRPC metadata keys and HTTP header names. |
| `metadata.max_entries` | int | `32` | |
| `metadata.max_total_bytes` | size | `8KiB` | |

## auth

All of `auth.client`, `auth.user`, `auth.control` are optional; an absent section leaves that surface unconfigured. A listener with `require_client_auth: true` needs `auth.client`.

### auth.client

Ostrel as OAuth 2.0 authorization server for Clients (`client_credentials` only) and the client registry. Changes need a restart.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `auth.client.issuer` | string | required | `iss` of issued tokens; the token endpoint is this plus `/oauth2/token` unless `token_endpoint` is set. |
| `auth.client.token_endpoint` | string | issuer + `/oauth2/token` | |
| `auth.client.audience` | string | `cluster.name` | `aud` of issued tokens. |
| `auth.client.token_ttl` | duration | `15m` | Access token lifetime (SDKs refresh at two-thirds). |
| `auth.client.token_rate_per_second` | int | `20` | Node-local token endpoint limit per source address and per `client_id` (at most 1,000,000). |
| `auth.client.token_burst` | int | `40` | Admitted at one instant (at most 10,000 and at most 60 seconds of the rate). Zero is refused. |
| `auth.client.signing_keys_env` / `signing_keys_file` | secret | required | JSON document `{"keys":[{"kid","status":"active"\|"verify_only","jwk"}]}`; exactly one `active`. Make entries with `ostrel keygen --kind signing`. |
| `auth.client.federation[].name` | string | required | Referenced by `clients[].methods.federation`. |
| `auth.client.federation[].issuer` | string | required | The trusted external issuer (`iss` of the assertion). |
| `auth.client.federation[].jwks_uri` | url | issuer discovery | Where its keys are fetched. |
| `auth.client.federation[].jwks_ca_file` | path | unset | CA for the JWKS fetch (e.g. the in-cluster CA). |
| `auth.client.federation[].jwks_bearer_token_file` | path | unset | A file read on every JWKS fetch and sent as bearer token (e.g. the service-account token). A path, not a secret reference. |
| `auth.client.federation[].audience` | string | required | Must be in the assertion's `aud`. |
| `auth.client.federation[].condition` | CEL bool over `claims` | unset | Extra filter, e.g. `claims.sub.startsWith('system:serviceaccount:')`. |
| `auth.client.federation[].client_id` | CEL string over `claims` | required | Maps the assertion to a client id, e.g. `claims.sub`. |
| `auth.client.federation[].clock_skew` | duration | `30s` | |
| `auth.client.clients[].id` | string | required | Client id. |
| `auth.client.clients[].enabled` | bool | `true` | A disabled or removed client is rejected after the restart that applied the change, even with an unexpired token. |
| `auth.client.clients[].labels` | map string→string | `{}` | Read by `client.labels` in CEL (tenancy, quotas, authz). |
| `auth.client.clients[].methods.federation` | list of federation names | `[]` | |
| `auth.client.clients[].methods.client_secret.hash` | argon2id PHC string | one of `hash` / `hash_env` / `hash_file` | From `ostrel secret hash`. Inline is allowed (a hash is not a secret); exactly one form. Dev/legacy only. |
| `auth.client.clients[].methods.client_secret.hash_env` / `hash_file` | reference | | |
| `auth.client.clients[].methods.private_key_jwt.jwks` | inline JWKS | exactly one of `jwks` / `jwks_uri` | Public keys the Client's assertions are verified with. |
| `auth.client.clients[].methods.private_key_jwt.jwks_uri` | url | | |
| `auth.client.clients_files` | list of globs | `[]` | Extra YAML files, each a list of clients with the same schema. |

Client methods in practice:

1. **Federation** (recommended on Kubernetes): the Client presents an external JWT (a projected service-account token, `audience: ostrel`, read by the SDK from `/var/run/secrets/ostrel/token`). Ostrel finds the entry by `iss`, verifies signature, `aud`, `exp`/`nbf`, evaluates `condition` then `client_id`; the id must exist in the registry, list this entry in `methods.federation` and be enabled. If the request also sent `client_id`, it must match.
2. **`private_key_jwt`**: assertion with `iss = sub = client_id`, `aud` the token endpoint URL (or the issuer), `exp` within 5 minutes, `jti` required.
3. **`client_secret`**: `client_secret_basic` or `client_secret_post` against the hash.

Kubernetes federation entry for an in-cluster issuer (the issuer is your cluster's service-account issuer; managed clusters publish a public OIDC issuer URL and JWKS instead):

```yaml
federation:
  - name: k8s
    issuer: https://kubernetes.default.svc.cluster.local
    jwks_uri: https://kubernetes.default.svc/openid/v1/jwks
    jwks_ca_file: /var/run/secrets/kubernetes.io/serviceaccount/ca.crt
    jwks_bearer_token_file: /var/run/secrets/kubernetes.io/serviceaccount/token
    audience: ostrel
    condition: "claims.sub.startsWith('system:serviceaccount:')"
    client_id: "claims.sub"
```

**The node pod must be able to read those two files.** The example Deployment sets `automountServiceAccountToken: false`, so `ca.crt` and `token` do not exist in it, and nothing warns: JWKS failures do not block readiness, so the node starts and reports ready, and every federated token is refused at call time. For this entry either mount a projected volume on the node pod at `/var/run/secrets/kubernetes.io/serviceaccount` (a `serviceAccountToken` source for `token` and the `kube-root-ca.crt` ConfigMap for `ca.crt`; a Kubernetes mechanism, untested by the project), or set `automountServiceAccountToken: true` on the node pod (its default mount path is that directory), or point `jwks_uri` at the cluster's public OIDC JWKS URL, which needs neither file. The Callers' own `/var/run/secrets/ostrel/token` is a different, projected token with `audience: ostrel`.

Reading the in-cluster JWKS endpoint may require binding the ClusterRole `system:service-account-issuer-discovery` to Ostrel's service account; managed clusters (EKS, GKE, AKS) are usually served from their public OIDC JWKS URL instead.

### auth.user

External OIDC issuers of on-behalf-of **user** tokens (Ostrel validates as a resource server).

| Key | Type | Default | Meaning |
|---|---|---|---|
| `auth.user.issuers[].name` | string | required | |
| `auth.user.issuers[].issuer` | string | required | |
| `auth.user.issuers[].jwks_uri` | url | OIDC discovery | |
| `auth.user.issuers[].audiences` | list | required | |
| `auth.user.issuers[].algorithms` | list | `[RS256, PS256, ES256, EdDSA]` | Allowed: `RS256 RS384 RS512 PS256 PS384 PS512 ES256 ES384 EdDSA`. `none` and HMAC cannot be configured. |
| `auth.user.issuers[].clock_skew` | duration | `30s` | |
| `auth.user.issuers[].attributes` | map name→CEL over `claims` | `{}` | Produces `user.subject`, `user.tenant`, `user.scopes`, … |
| `auth.user.issuers[].required_attributes` | list | `[]` | Attributes that must resolve, e.g. `[subject]`. |
| `auth.user.jwks.refresh_interval` | duration | `10m` | |
| `auth.user.jwks.min_refetch_interval` | duration | `30s` | Minimum between refetches on an unknown `kid`, per issuer. |
| `auth.user.jwks.fetch_timeout` | duration | `5s` | |

### auth.control

Who may use the control port (Admin API, UI, MCP, `ostrel ctl`, contract push).

| Key | Type | Default | Meaning |
|---|---|---|---|
| `auth.control.issuers[]` | same shape as `auth.user.issuers[]` | `[]` | Issuers of people's sign-in and of CI OIDC (e.g. `https://token.actions.githubusercontent.com` with `repository` as an attribute). Ostrel's own client issuer may be listed to let a Client act as an operator (the example does). |
| `auth.control.roles.viewer` / `operator` / `admin` | CEL bool over `control` | absent: held by nobody | admin includes operator includes viewer. |
| `auth.control.ui.issuer` | string | required with `ui` | Name of a control issuer the UI signs in with. |
| `auth.control.ui.client_id` | string | required with `ui` | |
| `auth.control.ui.client_secret_env` / `client_secret_file` | secret | unset | |
| `auth.control.ui.scopes` | list | `[openid]` | |
| `auth.control.ui.redirect_path` | string | `/ui/auth/callback` | A path under `/ui/` that no page serves. |
| `auth.control.cli.issuer` | string | required with `cli` | Name of a control issuer. |
| `auth.control.cli.client_id` | string | required with `cli` | A public client; device authorization grant, or authorization-code with PKCE on a loopback port. |
| `auth.control.cli.scopes` | list | `[openid]` | Add `offline_access` or the audience-selecting scope when the issuer needs it. |
| `auth.control.cli.audience` | string | unset | Audience as a request parameter (Auth0 style). |

### auth.authz

Rules for ops whose contract defines none (CEL, evaluated over `caller`, `call`, …).

| Key | Type | Default |
|---|---|---|
| `auth.authz.default_call` | CEL bool | `"false"` (deny when an op defines no rule) |
| `auth.authz.default_serve` | CEL bool | `"false"` |
| `auth.authz.default_cancel` | CEL bool | `(caller.client.id != "" && caller.client.id == call.client_id) \|\| (caller.scope != "" && caller.scope == call.scope)` |

### auth.cel

Limits on every CEL expression.

| Key | Type | Default |
|---|---|---|
| `auth.cel.max_expression_length` | int | `4096` |
| `auth.cel.max_cost` | int | `100000` |
| `auth.cel.eval_timeout` | duration | `10ms` |

### auth.token_cache

The tokens whose signature a node verified and does not verify again: Client access tokens and the bearer tokens of User and Control auth. An entry lives no longer than the `exp` of its token, and is dropped when the keys it was verified under change; a token that fails verification is never kept.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `auth.token_cache.capacity` | int | `1024` | Tokens kept per node (at most `1000000`), the one used least recently dropped first. `0` verifies every token on every request. A token revoked at its issuer stays accepted until its `exp`, and a removed key is noticed at the next key-set refresh. |

## registry

| Key | Type | Default | Meaning |
|---|---|---|---|
| `registry.retained_revisions` | int | `20` | Revisions kept per contract. |
| `registry.ownership[].prefix` | string | required | Package prefix, e.g. `acme.orders.`. |
| `registry.ownership[].allow` | CEL bool over `control` and `now` | required | Who may push contracts under the prefix, e.g. `has(control.repository) && control.repository == 'acme/orders-service'`; for GitHub Actions OIDC also pin the branch (map the token's `ref`, require `refs/heads/main`) and `repository_owner`, since a repository-only rule admits any branch, pull request and workflow of that repository (recipe in the clients skill's `references/registry.md`). The expression sees only `control` and `now`, so it cannot tell a `check` from a `push`: a token it admits can do both, and pull requests check with `ostrel contract check --offline` instead. The longest matching prefix decides; a package with no matching prefix may be pushed only by an `admin`; an `admin` may push any prefix and use `--force`. The rule alone authorizes `check` and `push` under its prefix: a CI identity needs a control issuer and a matching `allow` rule, and no `auth.control.roles` entry (a role would open the Admin API's read surface to it). |

## quotas

A list of Caller quotas, all matching quotas apply (stacking).

| Key | Type | Default | Meaning |
|---|---|---|---|
| `quotas[].name` | string | required | Unique per key. |
| `quotas[].ops` | list of op globs | required | e.g. `["acme.*"]`. |
| `quotas[].kind` | `rate` \| `concurrency` | required | |
| `quotas[].key` | CEL string | required | The counted identity, e.g. `tenant`, `client.id`, `user.subject`. `""` at call time means the quota does not apply to that call. A key that cannot be computed rejects the call `QUOTA_KEY_UNRESOLVED`. |
| `quotas[].rate_per_second` | float | for `rate` | Must be above zero. |
| `quotas[].burst` | int | for `rate` | Must be at least 1. |
| `quotas[].max_in_flight` | int | for `concurrency` | |
| `quotas[].mode` | `exact` \| `local` | `exact` | |

A refusal is `THROTTLED` with `retry_after`; no call is created. `config check` warns of a quota whose key can be empty for an unidentified Caller beside a listener with `require_client_auth: false`.

## crypto

Payload encryption: `crypto.payload_encryption.*`.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `provider` | `none` \| `static` \| `aws-kms` | `none` | Key provider for data-key wrapping. |
| `static.keys_env` / `keys_file` | secret | required for `static` | Document of master keys: one `active` wraps new data keys, `decrypt_only` unwrap older ones. Make entries with `ostrel keygen --kind payload`. |
| `aws_kms.key_id` | string | required for `aws-kms` | ARN or alias. |
| `aws_kms.region` | string | AWS default region chain | |
| `aws_kms.dek_scope` | `cluster` \| `tenant` \| `tenant_op` | `tenant_op` | Granularity of data keys. |
| `aws_kms.tenant_keys` | map tenant→key id | `{}` | Per-tenant master keys; requires `dek_scope` `tenant` or `tenant_op`. |
| `dek_rotation.max_age` | duration | `1h` | Data key lifetime. |
| `dek_rotation.max_uses` | int | `16777216` | |
| `dek_cache.max_entries` | int | `10000` | |
| `dek_cache.ttl` | duration | `5m` | A tenant key rotated at the key service is followed within this. |

Ops opt in with `encrypt_payloads`. The Backend never holds a data key in the clear; a node's memory does (the AWS SDK returns the key in a buffer the code cannot clear).

## observability

| Key | Type | Default | Meaning |
|---|---|---|---|
| `observability.otlp.endpoint` | url | required if `otlp` set | For `protocol: http` a base URL; `/v1/traces` is appended. Without `otlp` the node has no exporter at all. |
| `observability.otlp.protocol` | `grpc` \| `http` | `grpc` | |
| `observability.otlp.headers_env` / `headers_file` | secret | unset | `name=value` pairs, comma separated; never printed. |
| `observability.otlp.sample_ratio` | float | `1.0` | Of traces the node starts; sampling is parent-based. |
| `observability.metrics.exemplars` | bool | `false` | OpenMetrics exemplars with the trace id of a sampled call. |
| `observability.metrics.group_label` | bool | `true` | |
| `observability.logs.include_tenant` | bool | `true` | Also controls the tenant span attribute. |
| `observability.trace_user_attributes` | list of names | `[]` | User attributes copied to spans (opt-in, may be personal data). |
| `observability.log_user_attributes` | list of names | `[]` | Same for logs. |

## audit

| Key | Type | Default | Meaning |
|---|---|---|---|
| `audit.store_in_backend` | bool | `true` | |
| `audit.retention` | duration | `7d` | Records are removed by a sweep after this; never edited. |

## housekeeping

Reapers, sweepers and watchdog timings; leave the defaults unless you have measured a reason.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `housekeeping.reaper_interval` | duration | `1s` | |
| `housekeeping.reaper_batch` | int | `100` | |
| `housekeeping.sweep_interval` | duration | `30s` | |
| `housekeeping.sweep_batch` | int | `1000` | |
| `housekeeping.poll_interval` | duration | `1s` | Fallback polling for calls and queues. |
| `housekeeping.contracts_poll_interval` | duration | `10s` | |
| `housekeeping.dispatch_grace` | duration | `5s` | An ADMITTED call not dispatched by then is dispatched by a reaper. |
| `housekeeping.wait_recheck_interval` | duration | `2s` | |
| `housekeeping.stop_grace` | duration | unset (stopping attempts are held until their handler ends) | Optional bound on stopping attempts. |
| `housekeeping.claim_grace` | duration | `5s` | Minimum queue expiry: how long a call whose op has no `wait_for_responder` waits for a claim before ending `OVERLOADED`. |
| `housekeeping.invoke_keepalive_interval` | duration | `30s` | Application keepalive on `Invoke`/`Attach` streams; at most `1h`. |
| `housekeeping.local_group_weight` | int | `0` (off) | Extra draw shares of an `ANY` call for each eligible group the admitting node holds credits of. |

## sdk

| Key | Type | Default | Meaning |
|---|---|---|---|
| `sdk.supported_minor_window` | int | `4` | How many minor versions of SDK the node supports; SDKs below it are `REJECTED/SDK_UNSUPPORTED`. |

## What `config check` validates

`ostrel config check --config <file>` (add `--with-backend` to reach the Backend; `--no-secrets` to skip resolving references) checks: schema; uniqueness of listener names and binds; that all CEL expressions compile and type-check against their environments; that all `*_env` / `*_file` references resolve; `heartbeat_interval ≤ lease_ttl / 3`; defaults within caps; every `expose` label of `defaults.op_policy` served by some listener; glob syntax; quota definitions; crypto settings consistent; the UI keys. It warns without failing (to stderr, one per line, exit code stays 0) of a cluster quota whose key can be empty beside a `require_client_auth: false` listener, of a `heartbeat_interval` not above the Backend's `command_timeout` (Redis and Postgres alike), and of a missing `control.public_url` while MCP is on. A `backend.postgres.notifications.url_*` or `connections` beside `enabled: false`, and a schema name that is not a plain identifier, are each refused as structural errors; a URL `sslmode` of `prefer` or `allow` with `tls.enabled` unset is refused when the URL is read (at node start, or by `--with-backend`), so a refused handshake never falls back to plaintext.

## Policy resolution and caps

Each op's effective policy is: built-in defaults ⊕ `defaults.op_policy` ⊕ `ostrel.service_defaults` (service in the contract) ⊕ `ostrel.op` (op in the contract) ⊕ `groups.overrides` (only `group_max_in_flight`) → validated against `caps` → snapshotted into the call record at admission → ⊕ caller tightening (clamps only). Scalars: the higher layer wins when present. Messages merge field by field. Lists (`retry_on`, `expose`, `preferred`, …) replace the whole list when the higher layer's is non-empty. The UI and `ostrel ctl ops get <op>` show the layer each value came from (`builtin`, `cluster`, `service`, `op`, `group_override`, `caller`).

## Full annotated example

A cluster with Sentinel Redis, two listeners, federation, user and control auth, ownership of packages by repository, a tenant quota, payload encryption with AWS KMS and tracing. Adapt the names and addresses; every secret is a reference.

```yaml
cluster:
  name: prod-eu                      # appears in tokens (default aud), metrics, UI

backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL        # secret reference, never the URL itself
    mode: sentinel
    sentinel:
      master_name: ostrel
      nodes: ["redis-sentinel-0:26379", "redis-sentinel-1:26379", "redis-sentinel-2:26379"]
    tls: { enabled: true, ca_file: /etc/ostrel/redis-ca.pem }

listeners:
  - name: internal                   # SDKs: Callers and Responders
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
    require_client_auth: true
    serve_oauth: true                # /oauth2/token and /.well-known/*
  - name: public                     # browsers, curl; put an ingress in front
    kind: http
    bind: 0.0.0.0:7710
    expose: [public]
    require_client_auth: false
    accept_user_auth: true           # user tokens authenticate; needs auth.user
    http: { max_sync_wait: 30s }     # longer synchronous requests are answered 202 + Location

control:                             # Admin API, UI, MCP: internal only
  bind: 0.0.0.0:7790
  public_url: https://ostrel-control.internal.acme.com   # required for the UI; https
  session: { cookie_key_env: OSTREL_COOKIE_KEY, ttl: 8h }
  mcp: { enabled: true, allow_writes: false }

responders:
  lease_ttl: 30s
  heartbeat_interval: 10s            # at most lease_ttl / 3

defaults:
  op_policy:                         # the cluster layer under every contract
    timeout: 30s
    idempotency: { window: 1h }
    retry: { max_attempts: 1 }
    stream: { window_items: 64, idle_timeout: 5m }

caps:
  max_timeout: 4h
  max_capacity_per_session: 256

groups:
  overrides:
    - ops: ["acme.orders.v1.*"]      # glob over op ids
      group: billing
      group_max_in_flight: 40

tenancy:
  tenant: 'has(user.tenant) ? user.tenant : ("tenant" in client.labels ? client.labels["tenant"] : "")'

auth:
  client:
    issuer: https://ostrel.internal.acme.com
    audience: ostrel-prod
    token_ttl: 15m
    signing_keys_env: OSTREL_SIGNING_KEYS
    federation:
      - name: k8s
        issuer: https://oidc.eks.eu-west-1.amazonaws.com/id/EXAMPLE
        audience: ostrel
        client_id: "claims.sub"
    clients_files: [/etc/ostrel/clients/*.yaml]    # clients with methods.federation: [k8s], labels, ...
  user:
    issuers:
      - name: keycloak
        issuer: https://kc.acme.com/realms/main
        audiences: [ostrel-api]
        attributes:
          subject: "claims.sub"
          tenant: "claims['https://acme.com/tenant']"
          scopes: "claims.scope.split(' ')"
        required_attributes: [subject]
  control:
    issuers:
      - name: corp                   # people
        issuer: https://login.acme.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", email: "claims.email", groups: "claims.groups" }
      - name: github                 # CI: GitHub Actions OIDC
        issuer: https://token.actions.githubusercontent.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", repository: "claims.repository", owner: "claims.repository_owner", ref: "claims.ref" }
    roles:
      viewer: "has(control.email)"
      operator: "has(control.groups) && 'ostrel-operators' in control.groups"
      admin: "has(control.groups) && 'ostrel-admins' in control.groups"
    ui: { issuer: corp, client_id: ostrel-ui, client_secret_env: OSTREL_UI_CLIENT_SECRET, scopes: [openid, email, groups], redirect_path: /ui/auth/callback }
    cli: { issuer: corp, client_id: ostrel-cli }
    # Never grant a role on mere presence of a claim from a shared public issuer: every GitHub OIDC token
    # carries `sub`. CI needs no role: pin the repository (or subject prefix) and the branch in the `registry.ownership` rule that grants it its prefix.
  authz:
    default_call: "false"            # deny when an op defines no rule
    default_serve: "false"

registry:
  ownership:                         # who may push which packages
    - prefix: "acme.orders."
      allow: >-
        has(control.owner) && control.owner == 'acme' &&
        has(control.repository) && control.repository == 'acme/orders-service' &&
        has(control.ref) && control.ref == 'refs/heads/main'

quotas:
  - name: tenant-rate
    ops: ["acme.*"]
    kind: rate
    key: "tenant"
    rate_per_second: 200
    burst: 400

crypto:
  payload_encryption:
    provider: aws-kms
    aws_kms:
      key_id: alias/ostrel-prod
      region: eu-west-1
      dek_scope: tenant_op
    dek_rotation: { max_age: 1h, max_uses: 16777216 }
    dek_cache: { max_entries: 10000, ttl: 5m }

observability:
  otlp: { endpoint: "http://otel-collector.observability:4317", protocol: grpc, sample_ratio: 0.1 }
```

A client file under `clients_files` is a YAML list, for example:

```yaml
- id: "system:serviceaccount:payments:billing-worker"
  labels: { team: payments, tenant: acme, env: prod }
  methods:
    federation: [k8s]
- id: partner-gateway
  methods:
    private_key_jwt: { jwks_uri: https://partner.example.com/jwks.json }
```
