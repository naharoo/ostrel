# Ostrel operations reference

Day-2 work on a running cluster: upgrades, key rotation, the command line, troubleshooting by outcome, alerting, the audit log, Redis failover, the UI and MCP. Facts are those of the project's operations guide, specification and CLI; each statement was checked there. For the normative text fetch `docs/guide/operations.md`, `docs/spec/12-outcomes.md` and `docs/spec/25-auth.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

**Safety:** every command below that writes (`ostrel migrate`, `ostrel contract push`, `ostrel ctl calls cancel`, `calls cancel-bulk`, `registrations deregister`, `contracts delete`, secret and key changes, `kubectl apply`) is a mutation of a live system: show the user the exact command and what it changes, and wait for approval. Reads and `config check` are free.

## Contents

- [Upgrading](#upgrading)
- [Rolling restarts](#rolling-restarts)
- [Rotating a signing key](#rotating-a-signing-key)
- [Rotating a payload master key](#rotating-a-payload-master-key)
- [The ostrel command line](#the-ostrel-command-line)
- [ostrel ctl and the Admin API](#ostrel-ctl-and-the-admin-api)
- [Troubleshooting by outcome](#troubleshooting-by-outcome)
- [What to alert on](#what-to-alert-on)
- [The audit log](#the-audit-log)
- [Redis failover semantics](#redis-failover-semantics)
- [Postgres: failover, pooler and migrate](#postgres-failover-pooler-and-migrate)
- [The UI and MCP](#the-ui-and-mcp)
- [Tracing and payload logging](#tracing-and-payload-logging)
- [What a release contains](#what-a-release-contains)

## Upgrading

1. Read what changed between the deployed version and the target (release notes on github.com/naharoo/ostrel; there is no root changelog). Check `ostrel version` on the running nodes.
2. Run `ostrel config check --config <file>` with the **new** binary against the live config (and `--with-backend` where you can reach the Backend). A node that has `auth.control` configured and says nothing about the UI serves it and refuses to start, and `config check` refuses the file, until `control.public_url`, `control.session.cookie_key_env|file` and `auth.control.ui` are set or `control.ui.enabled: false`: set them *before* rolling.
3. Run `ostrel migrate --config <file>` **once**, to completion, with the new version, before any node of that version starts. It is idempotent. A node refuses to start on a layout older than it needs (the message says to run `ostrel migrate`) or newer than it supports, so migrate first and roll nodes after. Do not run it once per node or as a per-node pre-start step.
4. Roll the nodes one by one, keeping old nodes serving while a new one starts (`maxUnavailable: 0`).

With the example manifests (each step is a mutation: confirm first): `kubectl delete job ostrel-migrate --ignore-not-found`; apply `30-migrate-job.yaml`; `kubectl wait --for=condition=complete job/ostrel-migrate`; apply `40-node.yaml`. Applying the whole directory again does **not** do this: a Job's pod template cannot change, so the Job apply is refused while the nodes' apply goes on and they roll without the migration; the new nodes then refuse to start and the old ones keep serving, which a migrate and a second rollout repair.

After the rollout: `ostrel version` on a node (or the `version` label of `ostrel_build_info`, one series per node) shows a finished rollout; a mixed set shows a half-finished one. The effective config hash (`ostrel ctl config get`) means the same config at the same version and no more, because a version that adds a key with a default changes the hash of an unchanged file.

## Rolling restarts

- The drain: `node.drain_timeout` (30 s), `node.stream_drain_grace` (5 s, inside the drain), `node.shutdown_grace` (5 s) and `node.ready_grace` (0 s) are the node's own; the platform's termination grace must cover `drain_timeout` + the larger of 5 s and `shutdown_grace` + `ready_grace` + any pre-stop wait (`references/deployment.md`).
- **Streaming calls on the draining node end** with `STREAM_INTERRUPTED`.
- **A caller with no idempotency key sees `UNAVAILABLE` with `executed: UNKNOWN`** for a call whose stream broke before the node accepted it: the node may have admitted it, so it may run, and the SDK does not repeat it. Repeating can run it twice. Give the op an idempotency key (the SDK then resubmits and it answers once), or read the call back, or repeat only where running twice is harmless.
- **A Responder's move to another node is not instant**: a call admitted while it is away waits `housekeeping.claim_grace` (5 s) and ends `OVERLOADED` (`executed: NO`) unless the op declares `wait_for_responder` or retries including `OVERLOADED`, or at least two Responders per group are on different nodes.
- **A node needs at least two CPUs.**
- Take down at most the capacity you can lose: the example's PDB lets one node be unavailable at a time.

## Rotating a signing key

Tokens are signed with the one `active` key of the document in `OSTREL_SIGNING_KEYS` (`auth.client.signing_keys_env`; file form `signing_keys_file`). `verify_only` keys are accepted and published at `/.well-known/jwks.json`, not used to sign. `ostrel keygen --kind signing` (Ed25519 default, `--alg ES256` also) prints a new entry as JSON to stdout; the USER runs `keygen` and puts its output STRAIGHT into the secret store (for example piped to `kubectl create secret generic … --from-file=/dev/stdin`, or the platform's equivalent), never into a chat, a shell history or a lingering file; you do not run it, redirect its output to a file, print it or persist it. Three rolling restarts, never fewer:

1. Add the new key as `verify_only`; roll the nodes, so every node accepts it before any signs with it.
2. Make the new key `active` and the old one `verify_only`; roll the nodes. Tokens signed by either verify on any node meanwhile.
3. After `auth.client.token_ttl` (15 m default) and your clock skew have passed, remove the old key; roll the nodes.

The project runs all three restarts as a scenario with calls made throughout: after the third, every node refuses a token of the removed key and accepts one of the new. Node clocks matter here (token validity runs on the node's clock): keep NTP healthy.

## Rotating a payload master key

With `crypto.payload_encryption.provider: static`, the master keys are the entries of the document named by `static.keys_env` / `keys_file`: one `active` key wraps every new data key, `decrypt_only` keys unwrap data keys they wrapped before. `ostrel keygen --kind payload` makes an entry. The same handling applies: the user runs it straight into the secret store. A node reads the document at start, so rotation is rolling restarts in three steps:

1. Add the new key as `decrypt_only` beside the `active` one; roll. Every node now holds the new key before any wraps with it.
2. Make the new key `active` and the old one `decrypt_only`; roll. Meanwhile each node opens the data keys of both. **Do not skip step 1**: a node that does not hold a key cannot open a data key wrapped by it, and a call that needs that data key ends `INTERNAL`/`KEY_UNAVAILABLE`.
3. When every data key the old key wrapped has expired, remove it and roll. A data key lives `crypto.payload_encryption.dek_rotation.max_age` (1 h) plus the longest call, plus the longer of the dedup window and the result retention, plus a day. (Steps 1 and 2 are run by a project scenario; step 3 is not.)

With `aws-kms`, a tenant key is rotated at the key service; the data-key cache follows within `dek_cache.ttl` (5 m). A node caches the plaintext data key of each scope and clears its own copy on eviction; the AWS SDK's response buffer cannot be cleared, so treat a node's memory as holding data keys if your threat model includes reading freed heap. The Backend never holds a data key in the clear.

## The ostrel command line

Global flags: `--config <path>` (default `/etc/ostrel/ostrel.yaml`), `--log-format json|text` (default json), `--log-level`. Logging is configured by flags only, not in the YAML.

| Subcommand | Purpose | Mutates? |
|---|---|---|
| `ostrel serve` | Run a node (data listeners, control port, ops port, housekeeping). With `backend.kind: memory`, exactly one replica; it logs a warning at start and every 10 minutes. | runs a node |
| `ostrel migrate` | Initialise or upgrade the Backend layout; idempotent; exits 0 on success. Once per version, before the rollout. | **yes: Backend** |
| `ostrel dev` | Single-process development: in-memory Backend, permissive auth (any `client_id` gets a token, user tokens' claims used unverified), all listeners on loopback defaults, UI without login, loud banner. `--control-bind HOST:PORT` and `--data-bind HOST:PORT` are the only ways to put those binds off loopback, and the banner then names the exposure. The in-memory Backend is used regardless of config. | local only |
| `ostrel config check` | Load and fully validate the config (schema, CEL compilation, secret references, issuer URLs). Non-zero with a list of errors; warnings to stderr, exit 0. No Backend unless `--with-backend`; `--no-secrets` skips resolving references. | no |
| `ostrel contract check --package <pkg> <files…>` | Dry-run contract validation against a cluster (Admin API `:check`), or `--offline` for local checks only (no breaking-change check). Requires `--package` (the contract package the files declare); takes `.proto` files with `-I <dir>` for imports, or a prebuilt `FileDescriptorSet` via `--descriptor-set <file>` instead of files; takes `--server`. | no |
| `ostrel contract push --package <pkg> <files…>` | Push a contract through the Admin API; same `--package`, `-I` and `--descriptor-set` arguments as `check`; flag `--force` (admin only, breaking rollback). Takes `--server` (a global flag, as is `--insecure-http`; `OSTREL_CONTROL_URL` names the control plane when absent; the token is read from `OSTREL_TOKEN`, never from a flag). Allowed by the `registry.ownership` rule of the longest matching package prefix; with no matching prefix only an admin may push. The ownership rule alone authorizes both `check` and `push`: a token with no role may run them, and a token no rule admits gets 403: `ADMIN_ONLY` when no prefix matches the package, `NOT_OWNER` when the matching prefix's rule denies, and `FORCE_REQUIRES_ADMIN` for a non-admin `--force`. The CLI refuses a token over plain `http://` to a remote host unless `--insecure-http` is given, so CI wants an https control URL. | **yes: registry** |
| `ostrel keygen` | `--kind signing\|payload`, `--alg EdDSA\|ES256`; prints JSON to stdout. | no (prints key material) |
| `ostrel secret hash` | Reads a client secret on stdin, prints its argon2id PHC string. | no |
| `ostrel ctl …` | Control-plane CLI (below). | reads and writes |
| `ostrel version` | Binary version, Gateway protocol versions, supported SDK window, `features`. | no |

Also: if the executable's file name is `protoc-gen-ostrel` (a symlink), the binary acts as a protoc/buf plugin (see the companion skill `ostrel-clients`).

## ostrel ctl and the Admin API

`ostrel ctl` reads and operates a cluster through its control port. Name the port with `--server` (or `OSTREL_CONTROL_URL`) and give a token in `OSTREL_TOKEN`:

```sh
export OSTREL_CONTROL_URL=https://ostrel.example:7790
export OSTREL_TOKEN=…
ostrel ctl nodes list
ostrel ctl calls list --state RUNNING --op acme.orders.v1.Orders/Create
ostrel ctl --output json audit list --since 1h
ostrel ctl calls cancel c_… --reason "a stuck call"
```

- **Output**: `--output table` (default, for people), `json` or `yaml` (the answer whole, for scripts). Failure prints why on stderr and exits **1**. It exits **3** when it cannot tell whether a write was applied (the control plane answered that it may have been, HTTP 503; the audit log says `unconfirmed`): read the state before you repeat; a repeat of a single cancel is safe (`made: false`), and a repeated bulk cancel cancels only what still runs.
- **Subcommands**: `login`, `logout`, `whoami`; `nodes list`; `config get` (effective config and its hash); `contracts list | get <package> | revisions <package> | diff <package> <revision> <against> | delete <package>`; `ops list | get <op>` (effective policy with the layer of each field); `registrations list [--op --group] | deregister <reg-id>`; `calls list [--op --state --tenant] | get <call-id> | cancel <call-id> --reason … | cancel-bulk [--op --client-id --tenant --state] --reason … [--all]`; `dedup get --op --scope --key`; `audit list [--since 1h]`. Every `list` takes `--limit` (1 to 500; default follows every page). States: `ADMITTED WAITING QUEUED RUNNING BACKOFF COMPLETED NON_TERMINAL`. A cancel reason is 1 to 256 characters and is recorded.
- **Roles** (`auth.control.roles`): a **viewer** reads contracts, ops, registrations, calls, nodes, clients, listeners and `whoami`; an **operator** also cancels one call or every call matching a filter (`cancel-bulk`: at most 1,000 per request, says when more remain, `--all` repeats until none do), removes a registration (the Responder may register again at once) and reads dedup records; an **admin** also reads the audit log and the effective config, and deletes a contract nothing uses (on a Redis of several shards, a contract of more than 32 ops is refused with the limit and the count in the message: push it again with fewer ops, then delete it). A command a role may not run exits 1 and says which role it needs and which the token has (`Forbidden (403): the operator role is required and the bearer token grants viewer`).
- **Login** (`auth.control.cli` configured): `ostrel ctl --server <url> login` says which control plane and issuer, prints a verification URL and a code to stderr (device authorization grant; the authorization-code flow with PKCE on a loopback port where the issuer has none), and caches the login in `$XDG_CONFIG_HOME/ostrel/credentials.json` (`~/.config/ostrel/credentials.json`), a file only the user can read (`ostrel` refuses one others can read until `chmod 600`). One file holds logins to every cluster. `OSTREL_TOKEN`, when set, wins over the login (CI). An expired login refreshes itself when the issuer gave a refresh token. `logout` revokes the refresh token at the issuer's revocation endpoint (RFC 7009) and forgets the login on this machine whatever comes of it: a revocation that could not be made fails the command (exit code of a failed command) after the login is forgotten, and an issuer that names no revocation endpoint is a success with a note that the refresh token stays valid until it expires, so for a lost laptop revoke at the issuer yourself.
- A cancel ends the call `CANCELLED` for its caller and tells the Responder to stop; it is recorded with the operator's subject and reason.

## Troubleshooting by outcome

Every call ends with one outcome and an `executed` value (`YES`, `NO`, `UNKNOWN`). `UNKNOWN` means the handler may have run: never repeat an at-most-once op blindly. Outcomes an operator meets, and what each means operationally:

| Outcome (detail code) | Meaning | What to check |
|---|---|---|
| `OK` | handler returned success | |
| `APP_ERROR` | the handler returned a declared error (deterministic) | the application, not the gateway |
| `REJECTED` + reason | refused before dispatch, no record: `UNAUTHENTICATED` (token, issuer, `USER_AUTH_NOT_ACCEPTED`), `PERMISSION_DENIED` (authz rule; details never name the failing CEL clause, DEBUG logs on the node do), `NOT_FOUND` (unknown op, **not exposed on this listener**, unknown call id), `PAYLOAD_TOO_LARGE`, `UNSUPPORTED` (`PATTERN_UNSUPPORTED` on the HTTP edge, `CONTENT_TYPE_UNSUPPORTED`, `ACCEPT_UNSUPPORTED`, `METHOD_NOT_ALLOWED`), `POLICY_INVALID` (op marked invalid after a cap was lowered, `ostrel_registry_invalid_ops`; a quota that cannot be enforced; `QUOTA_KEY_UNRESOLVED`), `INCOMPATIBLE_CONTRACT`, `SDK_UNSUPPORTED` (SDK below `sdk.supported_minor_window`) | `expose` labels vs listener `expose`; `auth.authz`; caps; SDK version |
| `THROTTLED` | a Caller quota refused admission; names the quota; `retry_after`; no call created | `quotas`; `ostrel_token_requests_throttled_total` for the token endpoint |
| `OVERLOADED` | registrations exist but none claimed the call before `housekeeping.claim_grace`/queue expiry (capacity, group concurrency, a Responder mid-move); `executed: NO`, safe to repeat | `ostrel_responder_free_credits`, `group_max_in_flight`, Responder count, rollout in progress |
| `NO_RESPONDERS` | no live registration within `wait_for_responder`; `executed: NO` | `ostrel ctl registrations list --op …`; `absent(ostrel_registrations{op=…})` |
| `UNAVAILABLE` | the Backend was unreachable and the admission provably never ran (`BACKEND_NOT_CONFIRMING`: the node refuses admissions before asking the Backend because recent ones went unconfirmed) | Redis health, `ostrel_backend_errors_total` |
| `RESPONDER_LOST` | attempt lease expired: the Responder process died or was partitioned; `executed: UNKNOWN` | Responder logs, `responders.lease_ttl`, network |
| `RESPONDER_FAILED` | the handler crashed in a live process, or `INVALID_RESPONSE`, `UNDECLARED_ERROR`, `PROGRESS_TIMEOUT`, `DRAIN_TIMEOUT`; `executed: UNKNOWN` | Responder logs |
| `DEADLINE_EXCEEDED` | call deadline, `ATTEMPT_TIMEOUT`, or stream `IDLE_TIMEOUT` | op `timeout`, proxies shorter than `caps.max_timeout` |
| `CANCELLED` | explicit cancel, `CALLER_DETACHED` (a stream's caller left), or `COLLECT_SATISFIED` | audit log for operator cancels |
| `STREAM_INTERRUPTED` | a node under either side of a stream died or drained, or a Session dropped; `SEQ_GAP` | rollouts; node restarts |
| `INCOMPLETE` | a Broadcast collect policy was not satisfied | branch outcomes |
| `IDEMPOTENCY_CONFLICT` | same key, different request (or `ATTACH_OP_MISMATCH`) | the Caller's key scheme |
| `RESULT_EXPIRED` | a duplicate or attach found the call done but its result is not retained | `result_retention`, `max_cached_result_bytes` |
| `UNAVAILABLE` | `ADMISSION_QUEUE_FULL` (the node's admission queue held its bound) or `ADMISSION_DEADLINE_PASSED` (the call's deadline passed while it waited for a place); neither reached the Backend, so the call never ran | `ostrel_admission_refusals_total{reason}`, `ostrel_admission_queue_depth`, `node.admission_queue_bound`, `node.admission_max_in_flight` |
| `INTERNAL` | unexpected error; `BACKEND_AMBIGUOUS` (the Backend may have admitted it: the Caller attaches with the call id; `ostrel_unconfirmed_admissions_total`); `KEY_UNAVAILABLE` (undecryptable payload: a node lacks a master key; see key rotation) | node logs by `call_id`; Backend |

Where to look: `ostrel ctl calls get <call-id>` (record, attempts, outcome); `ostrel ctl ops get <op>` (effective policy and source layers); `ostrel ctl registrations list`; node logs (JSON; lines of a call carry `call_id`, `trace_id` and `span_id`); traces; the audit log. Error details Ostrel generates never contain tokens, secrets, internal hostnames or Backend error messages (those are logged with the `call_id`).

**Common cluster symptoms**

- *Node pods restart and in-flight calls fail.* Streaming calls on a stopping node end `STREAM_INTERRUPTED` by design; unary calls are not affected. A caller with no idempotency key sees `UNAVAILABLE`/`executed: UNKNOWN` for a call whose stream broke before acceptance. Check: is the restart a rolling restart (expected, see above) or a crash? Check termination grace vs the drain sum (a grace shorter than `drain_timeout` + the larger of 5 s and `shutdown_grace` + `ready_grace` + pre-stop kills the node mid-drain), `/livez` probe settings, memory limit (OOM kills), and that `ostrel migrate` ran before the rollout (new nodes refusing to start with "run ostrel migrate"). A node that cannot start on a Redis whose `maxmemory-policy` is not `noeviction` says so.
- *One shard of a sharded Redis is down.* The node stays ready while the home shard (the first listed) answers; registering and renewing go on for the shards that are up; the calls of the slots of the down shard fail as not executed (`UNAVAILABLE`, `executed: NO`) and the others run. `GET /api/v1/shards` (or `ostrel ctl`'s admin API) lists each shard with its endpoint, slot range and `reachable`/`unreachable`, and `ostrel_backend_shard_up{shard="N"}` is 0 for it; `ostrel_backend_requests_seconds` and `ostrel_backend_errors_total` also carry a series per shard index (beside `shard="all"`, which counts the node's request once while each shard it reached counts it again, so never sum across the `shard` label), which tells a slow or failing shard apart. A node is unready when the home shard does not answer, because its heartbeat, contracts and members live there.
- *A node will not become ready.* `/readyz` returns a JSON body listing failing checks: Backend reachable within 5 s (on a sharded Backend, the home shard answering), contracts loaded, signing keys loaded, config valid, not draining. JWKS fetch failures do **not** block readiness: tokens from that issuer fail until the keys are fetched.
- *A listener refused at startup.* `config check` names it: duplicate names or binds, `require_client_auth: true` without `auth.client`, `accept_user_auth: true` with `require_client_auth: false` and no `auth.user` issuer, both off, an `expose` label no listener serves, an unusable TLS file.
- *Tokens refused after a key change.* Rotation needs three restarts in order; a node holding only the old key cannot verify tokens signed with the new one.

## What to alert on

Every node serves Prometheus text on `/metrics` of the ops port (OpenMetrics with exemplars when requested and `observability.metrics.exemplars` is on). Starting points, to be tuned:

| Alert on | Expression | Why |
|---|---|---|
| Calls ending badly | `sum by (op) (rate(ostrel_calls_total{outcome!="OK"}[5m])) / sum by (op) (rate(ostrel_calls_total[5m])) > 0.05` | Includes cancels and rejections; narrow to outcomes you care about. |
| Slow calls | `histogram_quantile(0.99, sum by (le, op) (rate(ostrel_call_duration_seconds_bucket[5m])))` over your SLO | Latency of calls that ended. |
| The Backend failing | `sum by (method, kind) (rate(ostrel_backend_errors_total[5m])) > 0` | A failover or outage shows here first. |
| Admissions the Backend did not confirm | `sum(rate(ostrel_unconfirmed_admissions_total[5m])) > 0` | Calls ended `INTERNAL`/`BACKEND_AMBIGUOUS`; while it goes on a node refuses most admissions at once with `UNAVAILABLE/BACKEND_NOT_CONFIRMING`, which count in `ostrel_calls_total{outcome="UNAVAILABLE"}`, not here. |
| Admissions refused by the node | `sum by (reason) (rate(ostrel_admission_refusals_total[5m])) > 0` | `queue_full` and `deadline_passed` mean the node was offered more admissions than `node.admission_max_in_flight` lets through (they are also said in the log at warn level); `ostrel_admission_queue_depth` and `ostrel_admission_queue_wait_seconds` show how long they waited, the latter only for admissions that actually waited, deadline-refused ones included. The cap bounds admission tries only: on Postgres keep it under `backend.postgres.pool_size`; a Redis connection carries many commands at once, so `backend.redis.pool_size` is no bound on it. `backend_unconfirmed` is the `BACKEND_NOT_CONFIRMING` refusal above. All count in `ostrel_calls_total{outcome="UNAVAILABLE"}`. |
| Dispatches that found no local seat | `sum by (reason) (rate(ostrel_dispatch_local_refusals_total[5m]))` | Not an alert: why the combined step was not tried. `no_seat`: no Session of this node serves the op in the group; `no_room`: its seats were full or their Sessions stopped reading; `no_credit`: a seat had room and its registration no credit, which a claim in flight may hold. Compare with `ostrel_dispatch_local_total` and `ostrel_dispatch_remote_total`. |
| The Backend slow | `histogram_quantile(0.99, sum by (le, method) (rate(ostrel_backend_requests_seconds_bucket[5m])))` | Redis near its core. |
| Calls nobody serves | `ostrel_queue_depth > 0` for 5 minutes | The gauge carries `op` and `group`; no selector needed (`{group="*"}` matches a group *named* `*` and fires for nothing). |
| A group out of credit | `ostrel_queue_depth > 0 unless ostrel_responder_free_credits > 0` | Responders saturated or none left (a group with no registration is no longer exposed, so `== 0` would not match it). |
| An op with no Responder | `absent(ostrel_registrations{op="<an op you serve>"})` for 2 minutes, one rule per op | The series goes, it does not fall to 0; the `for` outlasts the ~20 s another node takes to expose the gauges. |
| Refused credentials | `sum by (surface, reason) (rate(ostrel_auth_failures_total[5m]))` | A burst is a misconfigured client or an attack. |
| Throttled token requests | `sum by (limit, client) (rate(ostrel_token_requests_throttled_total[5m])) > 0` | A Client (`limit="client"`) or address (`limit="source"`) over the token endpoint's limit: a retry loop or a flood. |
| Missing nodes | `(count(ostrel_build_info) or vector(0)) < N` | One series per node; `version` also shows a half-finished rollout. |
| Invalid ops | `max(ostrel_registry_invalid_ops) > 0` | Ops a lowered cap made invalid: calls are rejected `POLICY_INVALID`; readiness not affected. |

Other metrics: `ostrel_calls_in_flight` by `op`; `ostrel_connections` by `listener`; `ostrel_sessions`. **`ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations` and `ostrel_responder_free_credits` are facts of the cluster, exposed by one node at a time** (another takes over within about 20 s), without a `node` label: never `sum by (node)` them and never expect them from every node. Also watch Redis itself: `used_memory` against `maxmemory` (a full Redis with `noeviction` refuses writes), replication lag, connections against `maxclients`.

## The audit log

Every write of the Admin API is recorded whether allowed or refused, and so are contracts pushed, nodes started and requests the control port refused. Read as an admin:

```sh
ostrel ctl --output json audit list --since 1h
```

A record names the `action` (e.g. `call.cancelled`, `control.denied`), the `actor` (surface, subject, address), the `target`, the `details`, and the `outcome`: `accepted`, `denied` or `unconfirmed`. Newest first. Kept for `audit.retention` (7 days default) and then removed by a sweep; never edited. Every UI and MCP action is audited with its surface (`ui`, `mcp`).

## Redis failover semantics

Replication is asynchronous, so a lost primary takes with it the writes the replica had not received. As the project's failover scenarios run on real Redis containers:

- **A call whose writes were replicated survives**: the handler ran once, the result is recorded, a caller that attaches by call id gets it `OK`; a call admitted after the failover completes normally.
- **A call whose writes were not replicated is gone**: `GetCall` answers `NOT_FOUND` ("unknown call") on every node and an attach `REJECTED/NOT_FOUND` with `executed: NO`; the caller is never given a result for it. The handler had run, the work was done where the Backend has no record, and the call's dedup record is gone too: a repeat with the same idempotency key can run it again.
- **A call replicated in part resumes from its last replicated state** (the likely case): the handler that ran runs again only when the op is at-least-once and the call is redelivered or a retry policy applies; on an at-most-once op the attempt ends `RESPONDER_LOST` with `executed: UNKNOWN` and is not redelivered, and a result the caller was told may be gone.
- **Dedup records and quota counters may be lost the same way** (a duplicate can execute twice; a quota counts again from zero).
- **A caller attached during the failover can be told `INTERNAL`** with `executed: UNKNOWN` for a call that survives: every command fails while the primary is lost and a failed read answers `INTERNAL`, which the SDK does not retry. The call is intact: read it again by id once the new primary is named. A connection to the replaced primary fails once and is replaced by itself, one slot of `pool_size` per failure; zero refusals is not promised.
- **What narrows the window**: AOF, and `min-replicas-to-write` so the primary refuses writes it cannot replicate. `WAIT` answers only for the writes of the connection that sent it, so it is no check of a node's writes.
- **How nodes follow a failover**: (1) a fixed address that follows the primary (`mode: standalone`): a node whose connection dropped or timed out reconnects to that address; a Service does not reset established connections when its endpoint changes, so the node leaves a silent old connection after `command_timeout`; (2) Sentinel (`mode: sentinel`): replaced connections go through the Sentinels; with three Sentinels (quorum 2, `down-after-milliseconds` 1000, `failover-timeout` 3000) the nodes found the promoted replica about 2.5 s after the primary was lost. Until the new primary is named every command fails (`INTERNAL`, or `UNAVAILABLE` for an admission that provably did not run); a result a Responder reports meanwhile is refused as retryable and delivered at its next heartbeat (up to `responders.heartbeat_interval` later). The Redis adapter does not retry a command that failed on a dropped connection: a failed admission is repeated with the same call id within the call's budget and a Responder's result is delivered again. Longer Sentinel timings lengthen the outage: test in staging.

## Postgres: failover, pooler and migrate

- **Failover.** Postgres replication is asynchronous unless made synchronous, and what a lost primary takes with it is the same story as Redis above (survived, gone, or resumed from the last replicated state; an admission whose commit the node could not confirm is `INTERNAL` with `BACKEND_AMBIGUOUS` and counted in `ostrel_unconfirmed_admissions_total`). What narrows the window is **synchronous replication on the server**: `synchronous_commit` with `synchronous_standby_names`. A call survives a failover if every write of it reached the standby that was promoted. The nodes follow a failover through the multi-host URL with `target_session_attrs=read-write`, reconnecting until a host answers as the primary. The project's scenarios promote a standby: a replicated call survives and is served through the multi-host URL without a node restart, and an unconfirmed admission is unknown to the promoted standby. A caller's stream open when the primary was lost may end `INTERNAL` while the call survives: attach again by the call id. Verify your own failover in staging all the same.
- **Timeouts.** `backend.postgres.command_timeout` (2 s) is the `SET LOCAL statement_timeout` of each transaction, and every node of a deployment must have the same value, because the sweep that deletes claims a resend can still depend on keeps them for twice its own node's value past the replay window (and the sweep of dedup keeps an admit answer or a Dedup Record twice that value past its time to live), so a rollout that changes it must not run mixed; a live server cancels an overlong statement itself, and a server that answers nothing is given up at twice the timeout (the connection is dropped); reads a node makes together share one transaction and are given up at a command timeout for each read and one more, up to 33 for a batch of 32. A node makes at most three tries, capped by the call deadline alone — except an admission whose policy retries `UNAVAILABLE`, which keeps retrying for as long as its retry rule allows. Behind a pooler the TCP keepalives cover only the node-to-pooler socket: a dead Postgres behind a live PgBouncer is caught by the client's bound (twice `command_timeout`, a command timeout for each read and one more for reads made together), nothing sooner.
- **The pooler.** PgBouncer 1.21+ in transaction mode with `max_prepared_statements` above zero is required (the adapter prepares each function once per connection, 54 of them at layout 4, and `max_prepared_statements` is a least-recently-used cap for each server connection, so give it at least 54 for each deployment that shares the pooler, below which the adapter stays correct and silently parses again; an older PgBouncer, a zero, or another pooler fails the calls). Apart from those prepared statements the adapter keeps no session state, so only `LISTEN` needs care: notifications off (polling-only; set `housekeeping.poll_interval` to about 100 ms — each waiting party then asks the Backend ten times a second instead of once) or a direct listen URL past the pooler (`backend.postgres.notifications.url_env|url_file`).
- **Notifications prove themselves**: at start (and after every listen reconnect) the adapter sends itself a notice and refuses the start when it does not arrive within `command_timeout`, naming `backend.postgres.notifications`; a migrate-only run opens no listen connection, so `ostrel migrate` works through a pooler that allows no `LISTEN`.
- **`migrate` against a silent server.** One transaction under a transaction-scoped advisory lock, idempotent, safe run twice or by two nodes at once. Its batch parts are bounded at one `command_timeout` per `;` of their SQL plus two — the largest part counts ~650, so a server that froze but still acknowledges packets can hold a migrate for up to ~650 × `command_timeout` (about 22 minutes at the 2 s default) before it fails `Ambiguous`; a live, slow server is never cut short. After a real partition the server keeps the dead session's advisory lock until its own keepalive notices (about two hours at Postgres defaults): re-running stays safe but fails at the command timeout on the lock until the server lets go.
- **Autovacuum and sizing**: the hot tables (calls, invocations, expiry entries) churn on every call; watch `n_dead_tup` in `pg_stat_user_tables` and lower per-table `autovacuum_vacuum_scale_factor` if vacuum lags. The sweepers delete expired records (no native TTL), so disk returns only after vacuum. `pg_stat_database` and `pg_stat_statements` say where the time goes.

## The UI and MCP

Both are on the control port and are the Admin API with a different face: same reads, same roles, same audit events.

- **UI** at `/ui/`: Overview (calls in flight, queue depth, free credits, registrations, what needs attention, the nodes); Calls and one call (state, attempts, outcome, payloads; a Broadcast shows a branch per group; a stream shows each channel's last sequence and grant); Ops and one op (effective policy with the layer of each value, groups, registrations); Registrations (and removal); Contracts (revisions, diff, the rendered `.proto`, a no-effect check of a descriptor set); Dedup, Clients, Nodes, Config (with its hash) and Audit. A viewer reads, an operator also cancels and removes registrations, an admin also reveals payloads (only for an op marked inspectable; every reveal is audited; a finished Broadcast and a stream never offer one), reads config and audit, and deletes contracts.
- **Turning it on**: needs `control.public_url` (https unless loopback), `control.session.cookie_key_env|file` (all nodes share it) and `auth.control.ui` (issuer, client id, client secret); or `control.ui.enabled: false`. Sign-in is an OIDC authorization-code flow with PKCE; roles come from the claims by the CEL expressions of `auth.control.roles` (read per request, so a change reaches a signed-in person at once); a person who matches none gets no session. The session is a sealed cookie living `control.session.ttl` (8 h). **Signing out clears the cookie in that browser only**: to end every session at once, change the cookie key on all nodes. A session is valid only for the issuer `auth.control.ui.issuer` names now.
- **MCP** (`control.mcp.enabled`, default true) serves MCP over Streamable HTTP at `/mcp`. A client signs in with a token of an `auth.control` issuer; a 401 names the protected resource metadata at `/.well-known/oauth-protected-resource`, which names `control.public_url`. Without `public_url` the node serves no metadata (404) and `config check` and the node log warn; with it, `/mcp` answers only that URL's `Host` and the loopback names of its port, so an in-cluster agent must use the public address. Tools: `list_contracts`, `get_contract`, `diff_revisions`, `check_contract`, `list_ops`, `get_op_policy`, `list_registrations`, `list_calls`, `get_call`, `list_nodes`; for an operator `get_dedup_record`; for an admin `get_config` and `list_audit`. `cancel_call` exists only where `control.mcp.allow_writes` is `true`, and then only for an operator. A payload and a contract push are never offered through MCP. A client is offered only the tools its role holds.
- A dev node has no login and serves the UI to loopback only.

## Tracing and payload logging

- A node exports spans only when `observability.otlp` names a collector. Sampling is parent-based: a call whose Caller sent a trace context follows the Caller's sampled flag; a call with none starts a trace sampled when its id falls under `sample_ratio` (default 1.0). Spans: `ostrel.call {op}` (CLIENT, SDK), `ostrel.admit {op}` (SERVER, per admission), `ostrel.call`/`ostrel.attempt {op}` (INTERNAL/PRODUCER, from the node that ended the call or attempt), `ostrel.handle {op}` (CONSUMER, the Responder's SDK). A payload or token is never an attribute; `trace_user_attributes` and `log_user_attributes` are opt-in (may be personal data). Spans go through a bounded queue that drops and counts what does not fit.
- An op with `log_payloads: true` has its request and response logged (cut to 4 KiB, JSON) **only at log level DEBUG**, after decryption. DEBUG is global to the node: turning it on for any reason writes every opted-in op's payloads. Turn it on for one op while you investigate, not for a cluster. Tokens are never logged.

## What a release contains

A tag `vX.Y.Z` on `master` equal to the workspace version publishes: the image `ghcr.io/naharoo/ostrel:X.Y.Z` (linux/amd64 and arm64, distroless, user 65532; no `latest`; an existing version is refused), the two static musl binaries with `SHA256SUMS`, and the SDKs (PyPI, npm, crates.io, Maven Central) at the same version. `ostrel version` prints `"features":{"profiling":false,"test_clock":false}` for a shipped binary. The musl binaries use `mimalloc` (musl's own allocator measured between a fifth and a half of the glibc build's throughput).
