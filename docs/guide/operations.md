# Operating a cluster

What an operator needs once a cluster of nodes on Redis is running: what to give Redis, what a failover loses, how to upgrade and restart without losing a call, what to alert on, how to rotate a key, what a release contains, and what a node costs. [Deployment](deployment.md) shows how to run one; this page is what to know while it runs. A statement here was checked against the code or a test of the repository; where something is not checked the page says so.

## Redis

- **Supported servers.** Redis OSS 7.0 or later, or Valkey 7.2 or later, as one primary with replicas or as a Sentinel-managed set. Redis Cluster is not supported. TLS and ACL users are.
- **`maxmemory-policy` must be `noeviction`.** A node reads the policy with `CONFIG GET` as it connects and refuses to start on any other: an evicted key is a call or a registration that silently never existed. Where the node's user may not run `CONFIG` (a managed Redis), it cannot read the policy, warns, and starts: set `noeviction` yourself.
- **Connections.** Each node opens `backend.redis.pool_size` command connections (16 by default) and `backend.redis.pubsub_connections` connections for notifications (1 by default), and gives up on a command after `backend.redis.command_timeout` (2 s by default). A connection Redis drops, or on which a command gave up waiting, is replaced on its next use; a notification connection that stops answering a `PING` sent every `command_timeout` is reopened. A primary that is lost without closing its connections (its host is gone, the network is partitioned) is therefore left by each node after one `command_timeout` per connection, and by the notification connections within two.
- **Sizing.** Redis is the limit of a cluster, not the nodes: it runs every state change as a Lua script on one thread. At 64 calls in flight on the benchmark rig a call cost 10 to 11 script calls and 0.64 to 0.85 ms of Redis script time, with Redis near one core ([`benchmarks/m3.md`](../benchmarks/m3.md) has the measurement and what it ran on); that is a measurement, not a capacity plan. No figure for the memory a call holds in Redis was measured: size the memory from your payloads and from how long `defaults.op_policy.result_retention` and the op timeouts keep them, and watch `used_memory` against `maxmemory` while you ramp up, because a full Redis with `noeviction` refuses writes.
- **Persistence is your choice.** The specification recommends AOF with `appendfsync everysec`. Without persistence a Redis that restarts loses every call, registration and dedup record; with it, it loses at most what the last second held. The Redis in `deploy/examples/10-redis.yaml` runs with `--save ""` and `--appendonly no`: it is an example, not a production Redis.
- **ACL.** Redis checks the commands a script calls against the user's ACL, so the node's user needs every command the scripts use. The specification's recommended rule is `on >password ~PREFIX* &PREFIX* +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get`, where `PREFIX` is `backend.redis.key_prefix` (`ostrel:` by default); `&PREFIX*` is what lets the user publish and subscribe on Redis 7, and `+config|get` is the optional grant the policy check above uses. **The whole Backend conformance suite runs as a user with exactly this rule** (`on_redis_under_the_guides_acl`, on Redis 7.0 with the prefix `conformance-`; 427 tests, which fail in 355 places when the `&PREFIX*` part is taken out), so every command the scripts and the notifications use is granted by it; it is not run on Valkey or with a prefix other than the one a test makes, so try it on your own Redis with `ostrel migrate` and a call before you rely on it.

## When Redis fails over

Replication is asynchronous, so a primary that is lost takes with it the writes the replica had not received. What that means for a call, as the failover scenarios of the acceptance run it on real Redis containers (`m6_acceptance`):

- **A call whose writes were replicated survives.** The scenario admits a call, lets a Responder claim it, waits until a write made after that has been acknowledged by the replica, kills the primary and promotes the replica. The call completes through the promoted replica: the Responder's handler ran once, the result is recorded, and a caller that attaches to the call by its id gets it with the outcome `OK`. A call admitted after the failover completes normally.
- **A call whose writes were not replicated is gone.** With the replica's link to the primary cut before the call was admitted, then the same kill and promotion: `GetCall` of the call answers `NOT_FOUND` with the message `unknown call` on every node, and an attach is answered `REJECTED` with reason `NOT_FOUND` and `executed: NO`. A caller is never given a result for it and never waits for one. The Responder's handler had run, though, so the work was done where the Backend has no record of it, and the call's dedup record is gone with it: a repeat of it with the same idempotency key can run it a second time.
- **A call whose writes were replicated in part is the call as the promoted replica has it.** Replication is asynchronous, so the likely case after a failover is neither of the two above: the admission, the dispatch and the claim reached the replica and the result did not. The call resumes from its last replicated state: the handler that ran may run again (its attempt ends as `RESPONDER_LOST`, or the call is redelivered when the op is at-least-once), and a result the caller was told may be gone from the call. A party that asks is told what the replica holds, never a result it does not have. The scenario `m8_failover` runs this case on real Redis containers: the call is read as the replica has it, running and with no result, and when the clock passes the lease of its attempt the call ends `RESPONDER_LOST` with `executed: UNKNOWN` (the handler is not started again), or, on an op that retries a lost attempt, is redelivered and the handler is started a second time.
- **Dedup records and quotas may be lost the same way**, as the specification says (a duplicate can then execute twice; a quota counts again from zero); the scenarios do not exercise either.
- **A caller attached while the failover happens can be told `INTERNAL`** with `executed: UNKNOWN` for a call that survives. While the primary is lost every command of a node fails, and a read that fails answers `INTERNAL`, which the SDK does not retry; a connection to the replaced primary fails once and is replaced by itself, one slot of `backend.redis.pool_size` for each failure. The call is intact: read it again with its id once the new primary is named. A node repeats a read that failed once, so a pool of one slot answers it; a pool of several can still refuse a read up to once for every two slots and never again once its slots are replaced, and zero refusals is not promised ([ADR 0781](../adr/0781-a-party-may-be-refused-once-for-a-slot-of-the-pool-a-failover-left-dead-and-zero-refusals-is-not-promised.md)).
- **What narrows the window.** AOF, and `min-replicas-to-write` (a Redis setting) so that the primary refuses writes it cannot replicate. Redis's `WAIT` answers for the writes of the connection that sent it, so it is no check of a node's writes.

**How the nodes follow a failover.** Two shapes are built:

1. A **fixed address that follows the primary**: `backend.redis.mode: standalone` with a URL that a Kubernetes Service, a proxy or a DNS name moves to the promoted replica. A node whose connection dropped, or timed out, reconnects to that address. The scenarios run it twice: they re-point a relay at the replica and promote with `REPLICAOF NO ONE`, once with the connections to the old primary reset and once with them left open and silent, the node's `command_timeout` 5 s. A Service does not reset established connections when its endpoint changes, so the second is the case to expect behind one.
2. **Sentinel**: `backend.redis.mode: sentinel` with `backend.redis.sentinel.master_name` and `backend.redis.sentinel.nodes`. A connection that is replaced is replaced through the Sentinels, which name the current primary. A failover behind three Sentinels (quorum 2, `down-after-milliseconds` 1000, `failover-timeout` 3000) is run by `m6_acceptance`: the nodes find the replica the Sentinels promote by themselves, about 2.5 s after the primary is lost, and a call whose writes were replicated completes once. Until the Sentinels name the new primary every command of a node fails, so a party is told `INTERNAL` (or `UNAVAILABLE` for an admission that provably did not run); a result a Responder reports meanwhile is refused as retryable and delivered again at its next heartbeat, so a call can end up to `responders.heartbeat_interval` later. Longer Sentinel timings lengthen that outage; try yours in staging before you depend on them.

Either way the Redis adapter does not retry a command that failed on a dropped connection; what is repeated is decided above it (a failed admission is repeated with the same call id within the call's budget, and a Responder's result is delivered again).

## Upgrading

Run `ostrel migrate --config <file>` as a Job before each rollout. It initialises the Backend's layout or upgrades it, and is safe to run again. A node refuses to start on a layout older than it needs (the message says to run `ostrel migrate`) or newer than it supports, so roll the Job first and the nodes after it. With the example manifests that is: `kubectl delete job ostrel-migrate --ignore-not-found`, apply `30-migrate-job.yaml`, `kubectl wait --for=condition=complete job/ostrel-migrate`, then apply `40-node.yaml`. Applying the whole directory again does not do it: a Job's pod template cannot change, so the apply of the Job is refused while the apply of the nodes goes on, and the nodes roll without the migration. The new nodes then refuse to start and the old ones keep serving (`maxUnavailable: 0`), which a migrate and a second rollout repair. `ostrel config check --config <file>` validates a config without starting a node, and `--with-backend` also reaches the Backend it names. A node that has `auth.control` configured and says nothing about the UI now serves it and refuses to start without `control.public_url`, `control.session.cookie_key_env` (or `_file`) and `auth.control.ui`, or `control.ui.enabled: false`; set them before rolling ([the UI page](ui.md#turning-it-on)). `ostrel version` prints the binary's version, the Gateway protocol and the SDK versions it serves.

## Rolling restarts

[Deployment](deployment.md#rollouts-and-graceful-drain) describes the drain: on SIGTERM a node stops being ready, moves connections, Sessions and callers elsewhere, and unary calls are not affected, because their state is in the Backend. What to set and know:

- `node.drain_timeout` (30 s), `node.stream_drain_grace` (5 s) and `node.shutdown_grace` (5 s) are the node's own; `terminationGracePeriodSeconds` must cover the drain and the grace, and the example manifests set 45 s with a 5 s `preStop` wait (`/prestop?seconds=5` on the ops port). The `preStop` wait is a courtesy to callers (a connection to a node that is about to stop would wait for its timeout), not what keeps their calls.
- **Streaming calls on the draining node end** with `STREAM_INTERRUPTED`.
- **A caller with no idempotency key sees `UNAVAILABLE` with `executed: UNKNOWN`** for a call whose stream broke before the node accepted it: the node may have admitted the call before the stream broke, so the call may run, and the SDK does not repeat it for the caller. Repeating it can run it twice. Give the op an idempotency key, and the SDK submits it again and it answers once; without one, read the call back, or repeat it only where running it twice does no harm. A call with a key is submitted again by the SDK and answers once.
- **A Responder's move to another node is not instant.** A call admitted while it is away waits `housekeeping.claim_grace` (5 s) for a claim, then ends `OVERLOADED`. To ride through a restart, declare `wait_for_responder` on the ops, or retries that include `OVERLOADED`, or run at least two Responders per group, which only helps while their Sessions are on different nodes.
- **A node needs at least two CPUs** (the runtime has as many workers as the process has CPUs, a container's limit counts): a node's reaper kinds and sweepers each run on a task of their own, and on one worker a single blocking kind stops all the others.

## What to alert on

Every node serves Prometheus text on `/metrics` of the ops port; [Deployment](deployment.md#metrics-an-operator-alerts-on) says which gauges are facts of the cluster that one node exposes. Starting points, to be tuned to your traffic:

| Alert on | Expression | Why |
|---|---|---|
| Calls ending badly | `sum by (op) (rate(ostrel_calls_total{outcome!="OK"}[5m])) / sum by (op) (rate(ostrel_calls_total[5m])) > 0.05` | Includes cancels and rejections; narrow it to the outcomes you care about. |
| Slow calls | `histogram_quantile(0.99, sum by (le, op) (rate(ostrel_call_duration_seconds_bucket[5m])))` over your SLO | The latency of calls that ended. |
| The Backend failing | `sum by (method, kind) (rate(ostrel_backend_errors_total[5m])) > 0` | A failover or an outage shows here first. |
| The Backend slow | `histogram_quantile(0.99, sum by (le, method) (rate(ostrel_backend_requests_seconds_bucket[5m])))` | Redis near its core. |
| Calls nobody serves | `ostrel_queue_depth{group="*"} > 0` for 5 minutes | Calls waiting with no group to take them. |
| A group out of credit | `ostrel_queue_depth > 0 unless ostrel_responder_free_credits > 0` | Responders saturated, or none left: a group with no registration is no longer exposed, so `ostrel_responder_free_credits == 0` would not match it. |
| An op with no Responder | `absent(ostrel_registrations{op="<an op you serve>"})` for 2 minutes, one rule per op | An op that lost its last registration is no longer exposed: the series goes, it does not fall to 0, so `== 0` never fires. `absent` needs the list of ops you serve; the `for` outlasts the twenty seconds another node takes to expose the gauges when the one that did stops. |
| Refused credentials | `sum by (surface, reason) (rate(ostrel_auth_failures_total[5m]))` | A burst is a misconfigured client or an attack. |
| Throttled token requests | `sum by (limit, client) (rate(ostrel_token_requests_throttled_total[5m])) > 0` | A Client (`limit="client"`) or an address (`limit="source"`, with no client) over the limit of the token endpoint: a retry loop, or a flood. The refused request is answered `temporarily_unavailable` and counts as no refused credential. |
| Missing nodes | `(count(ostrel_build_info) or vector(0)) < N` | One series per node; `or vector(0)` makes it fire when every node is gone, where `count` of nothing is no value. `version` also shows a half-finished rollout. |
| Invalid ops | `max(ostrel_registry_invalid_ops) > 0` | Ops a lowered cap made invalid: calls to them are rejected with `POLICY_INVALID`, and readiness is not affected. |

## Looking at a cluster

- `ostrel ctl nodes list` lists the nodes the Backend knows, over the control port's `/api/v1/nodes`; `ostrel ctl calls list` and `ostrel ctl registrations list` list the calls and the registrations, and `ostrel ctl ops` shows the ops with their effective policy. A viewer reads, an operator cancels, an admin reads the audit log ([Deployment](deployment.md#operating-a-cluster-from-the-command-line)).
- The audit log records every write of the Admin API and every refusal, for `audit.retention` (7 days by default): `ostrel ctl --output json audit list --since 1h`.
- `ostrel ctl` leaves with 3 when it cannot tell whether a write was applied: read before you repeat.

## Rotating a signing key

Tokens are signed with the one `active` key of the keys in `OSTREL_SIGNING_KEYS` (`auth.client.signing_keys_env`; the file form is `signing_keys_file`); `verify_only` keys are accepted and published, not used to sign. `ostrel keygen --kind signing` makes an entry. Rotate with two rolling restarts and a third that removes the old key:

1. Add the new key as `verify_only`; restart the nodes, so every node accepts it before any signs with it.
2. Make the new key `active` and the old one `verify_only`; restart the nodes. Tokens signed by either verify on any node meanwhile.
3. After `auth.client.token_ttl` and your clock skew have passed, remove the old key; restart the nodes.

All three restarts are run by scenarios with calls made throughout (`key_rotation`): the first two keep the old key's tokens verifying on every node, and after the third every node refuses a token of the removed key and accepts one of the new.

## Rotating a payload master key

With the `static` key provider the master keys are the entries of the document that the `keys_env` (or `keys_file`) of the `static` section of `crypto.payload_encryption` names: one `active` key wraps every new data key, and `decrypt_only` keys unwrap the data keys they wrapped before. `ostrel keygen --kind payload` makes an entry. A node reads the document when it starts, so a rotation is rolling restarts, in three steps:

1. Add the new key as `decrypt_only`, beside the `active` one; restart the nodes. Every node now holds the new key before any wraps with it.
2. Make the new key `active` and the old one `decrypt_only`; restart the nodes. Meanwhile a node that has restarted wraps with the new key and a node that has not still wraps with the old one, and each opens the data keys of both, so no call and no stored answer is lost. Do not skip the first step: a node that does not hold a key cannot open a data key wrapped by it, and a call that needs that data key ends `INTERNAL`/`KEY_UNAVAILABLE`.
3. When every data key the old key wrapped has expired, remove it and restart the nodes. A data key lives `crypto.payload_encryption.dek_rotation.max_age`, plus the longest call, plus the longer of the dedup window and the result retention, plus a day.

The first two steps are run by a scenario with calls open throughout (`a_master_key_is_rotated_by_two_rolling_restarts_with_calls_open_throughout`): after the second restart of one node, a call it accepts is sealed under a data key wrapped by the new key and the old key wraps nothing new, and a node still on the first document opens that call. The third step is not run by a scenario. A tenant key of the `aws-kms` provider is rotated at the key service, which the data keys' cache follows within `crypto.payload_encryption.dek_cache.ttl`.

## What payload encryption leaves in a node's memory

A node caches the plaintext data key of each scope and clears its own copy when the key is evicted. The AWS SDK that the KMS provider uses returns the key in a response buffer (`Blob`) that this code cannot clear, so the key may stay in the freed heap of a node until that memory is overwritten, as in any process that holds a decrypted secret. The Backend never holds a data key in the clear; only the memory of a node does. An operator whose threat model includes reading a node's freed heap treats the node's memory as holding data keys.

## What a release contains

A tag `vX.Y.Z` that is on `master` and equals the workspace version publishes:

- **The image** `ghcr.io/naharoo/ostrel:X.Y.Z` for linux/amd64 and linux/arm64, on `gcr.io/distroless/static:nonroot` by digest, running as user 65532 with `/usr/local/bin/ostrel` as its entrypoint; the image test runs it with a read-only root filesystem. There is no `latest` tag, and a version already published is refused.
- **The binaries** `ostrel-x86_64-unknown-linux-musl` and `ostrel-aarch64-unknown-linux-musl`, static, with `SHA256SUMS`: check them with `sha256sum --check SHA256SUMS`. A tag with a `-` in it (`-rc1`) is marked a pre-release.
- **The report of its features**: `ostrel version` prints, for a shipped binary, `"features":{"profiling":false,"test_clock":false}`. A binary with either on is not a release: check it before you run one you did not take from a release.
- **The allocator**: the musl binaries use `mimalloc`, because musl's own allocator serialised a node's allocations and measured between a fifth and a half of the glibc build's throughput; with `mimalloc` it measured above it ([`benchmarks/m6.md`](../benchmarks/m6.md) has the method and the numbers).

## What an idle node costs

On the benchmark machine (a laptop's Docker VM, 12 CPUs), the release image with Redis, one listener and nothing calling it used a median of 28 to 30 MiB (two runs) and 0.3 % of one CPU, in 13 to 14 processes and threads, and its memory stood over a minute. About 21 MiB of that is `mimalloc`, which the musl binary uses: the same node read 7.4 MiB with musl's own allocator, which costs it half or more of its throughput under load. These are the cost of its Redis connections and housekeeping, not a sizing: a node under load is measured by `just bench`. The binaries are 27 MB (aarch64) and 31 MB (x86_64); the image is 29.6 MB.

## Before a release is tagged

- Run the scenarios against a real Keycloak, which CI does not run: `OSTREL_E2E_KEYCLOAK=1 just e2e -E 'test(/^m8_keycloak::/)'` (they start the issuer in a container).
- The publishing steps of `release.yml` (the login to the GitHub Container Registry that holds `ghcr.io/naharoo/ostrel`, `require-free-image-tag.sh`, the multi-arch push, `gh release create`) run only on a tag; everything before them is run by every pull request, and by hand with `workflow_dispatch`, which also asks each registry read-only what the tag would do. The first tag is therefore the first run of those steps, and a fix that run asks for is a fix of the workflow.
- The same workflow publishes the SDKs after the image, in the order image, PyPI, npm, crates.io, Maven Central, from the protected `release` environment, after a preflight of every credential and name. One version covers the whole repository and every release publishes every artefact, so a release always costs a version number; the list of what to create first is in `docs/milestones/M9.md`.

### Repairing a failed release

- **Re-run failed jobs** of the same workflow run. This is safe: each publishing job asks its registry first and skips what it already holds with identical content, so it completes the version; a registry that holds other content under the version fails the job and says so.
- **Never use "Re-run all jobs"**: the image job refuses an image of a version that exists, and every job after it is then skipped.
- **Bump the version, and tag again, only when the fix needs a commit**: the tag points at the commit that was released. A fix outside the repository (a registry setting, a secret, a trusted publisher, the environment) needs no new version. A failure before the image job (the preflight, the Maven validation) published nothing, so the tag can instead be deleted and pushed again on the fixed commit.
- A Maven deployment that was validated and never published is dropped by hand in the Central Portal (re-running `maven-validate` itself uploads another).
