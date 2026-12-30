# 7. Configuration system

## 7.1 Sources

1. **Built-in defaults** (compiled into the binary).
2. **Cluster config file** (YAML; mounted from a ConfigMap). Read **once at startup**; every change requires a (rolling) restart.
3. **Secrets** referenced from the config file via `*_env` (environment variable name) or `*_file` (file path) keys. For every secret field `foo`, the config accepts exactly one of `foo_env` or `foo_file`. Raw secrets MUST NOT appear in the file; `config check` rejects keys that look like inline secrets where a reference is expected.
4. **Contracts** (IDL options) in the Registry — live, no restart.
5. **Call-time options** from callers — may only tighten ([§10.3](10-op-policy.md)).
6. **Responder settings** at registration — may only narrow ([§18.4](18-responders.md)).

## 7.2 Op Policy resolution

For each op the **effective Op Policy** is computed as:

```
built-in defaults
  ⊕ config.defaults.op_policy
  ⊕ (ostrel.service_defaults) on the service      [SD layer]
  ⊕ (ostrel.op) on the rpc
  ⊕ config.groups.overrides (only group_max_in_flight per group)
  → validate against config.caps  (reject at registration; mark INVALID at startup re-validation)
  → snapshot into the call record at admission
  ⊕ caller tightening (per call; clamps only)
```

Merge rules (`⊕`):
- Scalar fields: the higher layer wins if the field is **present** (proto3 `optional` presence or non-`UNSPECIFIED` enum).
- Message fields: merged field-by-field recursively.
- Repeated fields (e.g. `retry.retry_on`, `expose`, `errors`, `group_selection.preferred`): the higher layer **replaces** the whole list if non-empty; [SD] the same holds for the map `group_selection.prefer_instance_labels`, whose wait `prefer_instance_wait` is a field of its own.
- Every resolved field records its **source layer** (`builtin`, `cluster`, `service`, `op`, `group_override`, `caller`) for display in the UI and Admin API ([§29](29-control-plane.md)).

## 7.3 Caps

`config.caps` sets hard upper bounds. An op whose resolved value exceeds a cap is **rejected at contract push/check** (never silently clamped). If a cap is lowered in config after contracts were registered, at startup the node marks the affected ops **INVALID**: calls to them are `REJECTED` with reason `POLICY_INVALID`, the condition is logged at ERROR, shown in the UI, and exported as metric `ostrel_registry_invalid_ops` (gauge). Readiness is not affected. [SD]

`config check` also fails if `defaults.op_policy` itself exceeds a cap.

Caps also bound values that are unset or unlimited ([ADR 0057](../adr/0057-cluster-policy-problems-and-never-empty-error-lists.md)). An unset `attempt_timeout` is bounded by the op's `timeout`, because an attempt cannot outlive its call, and that bound is checked against `max_attempt_timeout`. While `max_group_max_in_flight` is unset nothing bounds `group_max_in_flight`. Once an operator sets it, an unlimited `group_max_in_flight` exceeds it like a value above it. [SD]

## 7.4 Config file reference

The effective config (every default applied) has one canonical rendering: JSON with the key names of this reference, object keys sorted and no whitespace, a duration or size in the one spelling the file reads, and each secret as the `foo_env` or `foo_file` key that references it, never its value. The config hash is `sha256:` and the SHA-256 of that rendering in hex. The rendering and the hash also cover the clients the node loaded, as a `loaded_clients` member that maps each client id to the digest of its entry (the entries of `auth.client.clients` and of every file `auth.client.clients_files` names), so two nodes whose client files differ report two hashes [SD] ([ADR 0645](../adr/0645-the-config-hash-covers-the-loaded-clients-as-digests-and-means-the-same-config-at-the-same-version.md)); and because every default is applied, a version that adds a key with a default changes the hash of an unchanged file, so across a rolling upgrade the hash tells the same config *at the same version* and no more [SD]. `node.started` records it and `GET /config` serves both [SD] ([ADR 0380](../adr/0380-the-config-hash-is-the-sha-256-of-the-canonical-rendering-of-the-effective-config.md), [ADR 0381](../adr/0381-the-config-tree-serialises-with-the-key-names-it-is-read-with-and-a-secret-as-its-reference.md)).

All durations are strings of one or more `<digits><unit>` components with nothing between them, units `d`, `h`, `m`, `s` or `ms` from largest to smallest and each at most once (`"30s"`, `"15m"`, `"4h"`, `"1h30m"`, `"250ms"`); signs, fractions, spaces and a number without a unit are rejected ([ADR 0049](../adr/0049-ostrel-duration-grammar.md)). Contract option durations and duration headers use the same grammar. All sizes are strings with IEC units (`"1MiB"`) or integers (bytes). Unknown keys are an error. A section the schema accepts and no code of the node reads yet is reported by `config check` as a warning with the rule code `SECTION_INERT` ("this release accepts the section and does nothing with it") and at the node's start as a warning that names the section, when the file sets it to anything but what a file without it gets [SD]; a section leaves the list in the change that builds its reader, and this release has none on it. The full annotated example is [Appendix B](b-example-config.md); the schema:

```yaml
cluster:
  name: string                       # REQUIRED; appears in tokens (aud default), metrics, UI

node:
  drain_timeout: duration            # [SD] 30s
  stream_drain_grace: duration       # [SD] 5s ; must be less than drain_timeout
  shutdown_grace: duration           # [SD] 5s ; after drain_timeout, how long the cut connections, the housekeeping's stop and the giving up of the node's lease are waited for; > 0
  ready_grace: duration              # [SD] 0s ; after the node marks itself not ready, how long it goes on accepting connections before it stops accepting (§6.5)
  admission_queue_bound: int         # [SD] 8192 ; how many admissions of this node may wait for a place under the cap; one more is refused UNAVAILABLE/ADMISSION_QUEUE_FULL; >= 1 (§11.1)
  admission_max_in_flight: int       # [SD] 128 ; how many admission tries of this node are in flight to the Backend; renewals, completions and claims are not counted, nor does it divide the Backend's transport; keep it under the Postgres Backend's pool_size, whose connections run one command at a time; a Redis connection carries many commands at once, so the Redis pool_size is no bound on it; >= 1 (§11.1)

backend:
  kind: memory | redis | postgres    # REQUIRED
  redis:
    url_env | url_file: string       # redis[s]://user:pass@host:port/db  (secret)
    shards: [{ url_env | url_file, mode, sentinel, tls, pool_size }] # [SD] instead of the url_* key: one endpoint per shard, in the order of the shard indices (1 to 1024, no two alike); one entry with none of the options is the same as the plain key (ADR 1523). An entry may set the options that identify and connect to its server (`mode`, `sentinel`, `tls`, `pool_size`), each replacing the section's whole where it is set, so that shards may follow Sentinel masters of their own (two shards that name the same master on sentinels that share a node are one keyspace and refused; a standalone shard beside Sentinel ones needs a standalone section, each Sentinel shard setting its own `mode` and `sentinel`); `command_timeout`, `key_prefix` and `pubsub_connections` are the section's on every shard and are refused on an entry by name (ADR 1575)
    mode: standalone | sentinel      # [SD] standalone
    sentinel: { master_name: string, nodes: [host:port], password_env|password_file }
    tls: { enabled: bool, ca_file: path, client_cert: { cert_file: path, key_env|key_file }, insecure_skip_verify: false }   # [SD] client_cert; TLS when enabled or the URL is rediss:// / valkeys:// (ADR 0065)
    key_prefix: string               # [SD] "ostrel:"
    pool_size: int                   # [SD] 4 multiplexed command connections per node
    pubsub_connections: int          # [SD] 1
    command_timeout: duration        # [SD] 2s ; node retry budget for backend calls = 3 tries, capped by the call deadline (§19.5)
  postgres:                          # read when kind is postgres (§21a, ADR 1300)
    url_env | url_file: string       # postgres[ql]://user:pass@host:port/db, several hosts and target_session_attrs=read-write allowed  (secret)
    schema: string                   # "ostrel" ; one schema for each deployment; a plain identifier
    pool_size: int                   # 16 command connections per node
    command_timeout: duration        # 2s ; SET LOCAL statement_timeout of each transaction, twice it as the client's bound on a command whose server answers nothing, and for the reads a node coalesces into one transaction a command timeout for each read and one more, at most 33 command timeouts for a batch of 32 (the connection is dropped and the command fails ambiguous or not executed, so a silent server costs twice the command timeout per try, and up to 33 times it for a try that carries a batch of reads, which every read of the batch shares), and the node retry budget for backend calls = 3 tries, capped by the call deadline (§19.5)
    tls: { enabled: bool, ca_file: path, client_cert: { cert_file: path, key_env|key_file }, insecure_skip_verify: false }   # as for redis; [SD] TLS is asked for only by `enabled` or a URL `sslmode` of `require`, `verify-ca` or `verify-full`; a URL `sslmode` of `prefer` or `allow` with `enabled` unset is refused as an invalid setting naming this key, so that a refused handshake refuses the start and never falls back to plaintext
    notifications:
      enabled: bool                  # true ; false = polling only, no LISTEN, capabilities say notifications: false
      url_env | url_file: string     # optional; a direct URL for the LISTEN connections alone (a pooled main URL keeps notifications on behind a transaction pooler)
      connections: int               # 1 ; LISTEN connections, 1 to 16 (the Postgres channels of a deployment)

listeners:                           # REQUIRED, ≥1 data listener
  - name: string                     # unique
    kind: grpc | http
    bind: "host:port"
    tls: { cert_file: path, key_file: path }   # optional; omit when mesh/ingress terminates TLS; [SD] loaded at start and refused naming its key where unusable, ALPN h2 and http/1.1, no client certificate asked (ADR 0282); read again every 5 s on the node's clock, the new material serving the connections accepted after it and an unusable file leaving the old in use with a warning (ADR 0348)
    expose: [label]                  # visibility labels this listener serves; [SD] default ["internal"]
    require_client_auth: bool        # [SD] true; a listener that requires it needs the `auth.client` section (config check)
    accept_user_auth: bool           # [SD] true; off: a call that carries a user token is `REJECTED/UNAUTHENTICATED`, `detail_code: USER_AUTH_NOT_ACCEPTED`, before the token is verified; off together with `require_client_auth: false` is refused by config check at this key, since nothing could authenticate [SD]; on together with `require_client_auth: false` is refused at this key where `auth.user` names no issuer, since no user token could verify [SD]
    serve_oauth: bool                # serve /oauth2/token + /.well-known/* on this port; [SD] true for grpc kind
    max_connections: int             # [SD] 10000; a connection past it is closed as it is accepted, before a byte of it is read, and the open ones are untouched [SD] (ADR 0283); a connection holds its place only until its first request arrives, 30 s after its TLS handshake or its accept [SD] (ADR 0287)
    max_concurrent_streams_per_connection: int   # [SD] 1000 (grpc); streams one connection may have open, a stream past it is refused (§23.3)
    max_streams_per_user: int        # [SD] 64 (grpc; ignored on http, which has `http.max_event_streams_per_user`); the `Invoke` and `Attach` streams one user may hold open on this listener of one node, the next is `RESOURCE_EXHAUSTED` before the call is admitted (ADR 0743, ADR 0714)
    keepalive: { interval: duration, timeout: duration }   # [SD] the HTTP/2 PING of the listener's connections, and the longest an HTTP/1.1 connection waits for its next request, `interval` + `timeout`, on the node's Clock (ADR 0284, ADR 0320). The same timer, which is hyper's header read timeout on the node's Clock and so the one timer of both, also ends a request whose headers have not arrived within `interval` + `timeout` of the previous response, on an HTTP/1.1 connection, so a client that sends its headers slowly is cut at the bound as an idle one is, and there is no second key for it [SD] (ADR 0320); the first request of a connection has the longer of that bound and 30 s, the same 30 s as `max_connections` gives it, because the timer starts at the connection's first read [SD] (ADR 0589)
    max_message_bytes: size          # [SD] 32MiB; the largest gRPC message of a grpc listener (ignored on http), at least the larger of caps.max_request_bytes and caps.max_response_bytes plus the framing of a message, a sealed payload's envelope, the names of an op, the bounded fields of a call, the fixed fields of an invocation and `metadata.max_total_bytes` with the framing of its `metadata.max_entries` entries (ADR 0321, ADR 0326, ADR 0716)
    trusted_proxies: [cidr]          # proxies whose X-Forwarded-For names the client: audit/logs, token endpoint per-IP limit (§25.2.1)
    http:                            # kind: http only
      sse_keepalive_interval: duration           # [SD] 15s
      max_sync_wait: duration        # [SD] 60s; longer sync requests are auto-converted to async (§24.3)
      max_body_bytes: size           # [SD] = caps.max_request_bytes
      max_event_streams_per_user: int  # [SD] 16; the event streams one user (else one client, else one connection address) may hold open on this listener of one node, the next is 429 `THROTTLED` (ADR 0590)
      body_read_timeout: duration    # [SD] 1m; the longest a request body may take to arrive, whole, past which the request is 400 (ADR 0590)
      cors:                          # [SD] optional; absent = CORS disabled (§24.9)
        allowed_origins: [string]
        max_age: duration

control:
  bind: "host:port"                  # [SD] 0.0.0.0:7790
  public_url: url                    # REQUIRED if ui.enabled (OIDC redirect base)
  ui: { enabled: bool }              # [SD] true; a node that asks a token of its control port and serves the UI REQUIRES public_url, session.cookie_key_* and auth.control.ui (config check)
  mcp: { enabled: bool, allow_writes: bool }   # [SD] true, false
  session: { cookie_key_env|cookie_key_file, ttl: duration }   # [SD] ttl 8h
  trusted_proxies: [cidr]            # [SD] proxies whose X-Forwarded-For names the client of a control port request; none by default (§25.2.1)

ops:
  bind: "host:port"                  # [SD] 0.0.0.0:9090

responders:
  lease_ttl: duration                # [SD] 30s
  heartbeat_interval: duration       # [SD] 10s ; MUST be ≤ lease_ttl/3 (config check)
  max_registrations_per_session: int # [SD] 64

defaults:
  op_policy: OpPolicy                # same fields as (ostrel.op), YAML form (§10)

caps:
  max_timeout: duration              # [SD] 4h
  max_attempt_timeout: duration      # [SD] = max_timeout
  max_wait_for_responder: duration   # [SD] 1h
  max_retry_attempts: int            # [SD] 10
  max_redeliveries: int              # [SD] 10
  max_request_bytes: size            # [SD] 16MiB
  max_response_bytes: size           # [SD] 16MiB
  max_cached_result_bytes: size      # [SD] 4MiB
  max_dedup_window: duration         # [SD] 7d
  max_result_retention: duration     # [SD] 24h
  max_stream_window_items: int       # [SD] 4096
  max_stream_window_bytes: size      # [SD] 64MiB
  max_item_bytes: size               # [SD] 16MiB
  max_idle_timeout: duration         # [SD] 24h
  max_capacity_per_session: int      # [SD] 1024
  max_group_max_in_flight: int       # [SD] unset = no cap (was 100000; changed by ADR 0057)

groups:
  overrides:                         # per-group values that are deployment facts
    - ops: [op-glob]                 # e.g. "acme.orders.v1.*" ; glob over OpId
      group: string
      group_max_in_flight: int

tenancy:
  tenant: cel-string-expr            # [SD] see §25.5

metadata:                            # custom caller→responder metadata
  allowed_prefixes: [string]         # [SD] ["x-ostrel-meta-"] ; lowercase; applies to gRPC metadata keys and HTTP header names
  max_entries: int                   # [SD] 32
  max_total_bytes: size              # [SD] 8KiB

auth:
  client: ClientAuthConfig           # §25.2.3 (issuer, token_endpoint?, audience, token_ttl, token_rate_per_second [SD] 20, token_burst [SD] 40, signing_keys_env|file,
                                     #          federation[] {name, issuer, jwks_uri?, jwks_ca_file?, jwks_bearer_token_file?,
                                     #          audience, condition?, client_id, clock_skew?}, clients[], clients_files[])
  user: UserAuthConfig               # §25.3
  control: ControlAuthConfig         # §25.4
  authz:
    default_call: cel-bool-expr      # [SD] "false"  (deny when an op defines no rule)
    default_serve: cel-bool-expr     # [SD] "false"
    default_cancel: cel-bool-expr    # [SD] '(caller.client.id != "" && caller.client.id == call.client_id) || (caller.scope != "" && caller.scope == call.scope)'
  cel:
    max_expression_length: int       # [SD] 4096
    max_cost: int                    # [SD] 100000 evaluation cost units
    eval_timeout: duration           # [SD] 10ms
  token_cache:
    capacity: int                    # [SD] 1024 verified tokens kept per node, at most 1000000; 0 verifies every token every time

registry:
  retained_revisions: int            # [SD] 20
  ownership:
    - prefix: string                 # package prefix, e.g. "acme.orders."
      allow: cel-bool-expr           # over `control` identity, e.g. "'team-orders' in control.groups"

quotas: [QuotaConfig]                # §26.1

crypto:
  payload_encryption:                # §27
    provider: none | static | aws-kms          # default none
    static: { keys_env | keys_file }
    aws_kms:
      key_id: string                 # ARN or alias
      region: string
      dek_scope: cluster | tenant | tenant_op  # [SD] tenant_op
      tenant_keys: { <tenant>: key_id }        # requires dek_scope tenant|tenant_op (config check)
    dek_rotation: { max_age: duration, max_uses: int }     # [SD] 1h, 16777216
    dek_cache: { max_entries: int, ttl: duration }         # [SD] 10000, 5m

observability:
  otlp: { endpoint: url, protocol: grpc | http, headers_env|headers_file, sample_ratio: float }  # [SD] ratio 1.0 parent-based
  metrics: { exemplars: bool, group_label: bool }          # defaults false, true
  logs: { include_tenant: bool }     # [SD] true
  trace_user_attributes: [name]      # attributes copied to spans (opt-in, PII); default []
  log_user_attributes: [name]        # same for logs; default []

audit:
  store_in_backend: bool             # [SD] true
  retention: duration                # [SD] 7d

housekeeping:
  reaper_interval: duration          # [SD] 1s
  reaper_batch: int                  # [SD] 100
  sweep_interval: duration           # [SD] 30s (backends with native_expiry MAY run less often, §22.3)
  sweep_batch: int                   # [SD] 1000
  poll_interval: duration            # [SD] 1s  fallback polling for calls/queues (§22.4)
  contracts_poll_interval: duration  # [SD] 10s
  dispatch_grace: duration           # [SD] 5s  watchdog: an ADMITTED call not dispatched by then is dispatched by a reaper (§11.5)
  wait_recheck_interval: duration    # [SD] 2s  backend-driven waits re-check membership this often (§11.5)
  stop_grace: duration               # [SD] default unset (strict L32/L33); optional bound on stopping attempts (§11.11)
  claim_grace: duration              # [SD] 5s  minimum queue expiry (§11.5)
  invoke_keepalive_interval: duration   # [SD] 30s application keepalive on Invoke/Attach (§6.6); at most 1h, which a caller reads as its longest
  local_group_weight: int            # [SD] 0 (off)  extra draw shares of an ANY call for each eligible group the admitting node holds credits of (§11.4)

sdk:
  supported_minor_window: int        # 4  (L119)
```

`config check` validates: schema, a `backend.postgres.notifications.url_env`, `url_file` or `connections` set beside `enabled: false` (a structural violation), uniqueness of listener names and binds, all CEL expressions compile and type-check against their environments, all `*_env`/`*_file` references resolve (unless `--no-secrets`), `heartbeat_interval ≤ lease_ttl / 3`, defaults within caps, every `expose` label of `defaults.op_policy` is served by some listener, glob syntax, quota definitions, crypto settings consistent. It also warns, without failing, of a cluster quota whose key can be empty for a caller nobody identified beside a listener with `require_client_auth: false` ([§26.1](26-quotas-capacity.md)); the warnings go to the error stream, one per line, and the exit code stays zero [SD] ([ADR 0205](../adr/0205-config-check-prints-its-warnings-on-the-error-stream-and-exits-zero.md)). [SD] It also warns, with the code `HEARTBEAT_NOT_ABOVE_COMMAND_TIMEOUT`, of a `responders.heartbeat_interval` that is not greater than `backend.redis.command_timeout`, or than `backend.postgres.command_timeout` when the kind is `postgres` ([ADR 0558](../adr/0558-a-heartbeat-step-asks-the-renewal-of-the-leases-and-the-pass-of-the-attempts-at-once-each-kept-or-given-up-on-its-own-and-config-check-warns-of-a-heartbeat-interval-not-above-the-redis-command-timeout.md)).
