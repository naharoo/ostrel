# Ostrel deployment reference

Read this when designing or reviewing a deployment on any platform. Facts are those of the project's deployment guide and specification; where this file derives beyond what the project tests, it says so. For the normative text fetch `docs/guide/deployment.md`, `docs/guide/operations.md` and `docs/spec/06-deployment-runtime.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [The invariants, with reasons](#the-invariants-with-reasons)
- [Port and exposure matrix](#port-and-exposure-matrix)
- [Probes, termination grace and drain](#probes-termination-grace-and-drain)
- [TLS and certificate rotation](#tls-and-certificate-rotation)
- [Backend requirements: Redis, Valkey or Postgres](#backend-requirements-redis-valkey-or-postgres)
- [Sizing honesty](#sizing-honesty)
- [Service meshes, ingresses and load balancers](#service-meshes-ingresses-and-load-balancers)
- [The eight example manifests, one by one](#the-eight-example-manifests-one-by-one)
- [From the example to production](#from-the-example-to-production)
- [Non-Kubernetes mappings (untested by the project)](#non-kubernetes-mappings-untested-by-the-project)

## The invariants, with reasons

The production shape is N stateless nodes sharing a Redis (or Valkey) Backend. What follows holds on Kubernetes, ECS, VMs and bare metal alike.

1. **Stateless nodes.** All shared state (call state, queues, leases, stream items) lives in the Backend, and every node runs the reapers that recover work from a dead peer. So any node can be killed at any time without losing a unary call, and capacity is added by adding identical replicas. *Clocks:* call-state correctness does not depend on a node's clock, because the Backend supplies the time. Token checks (`exp`, `nbf`, `iat`, with a 30 s leeway) and key-rotation timing do run on the node's clock, so nodes still need normal time synchronisation (NTP).
2. **One binary.** The static musl binaries `ostrel-x86_64-unknown-linux-musl` and `ostrel-aarch64-unknown-linux-musl` (with `SHA256SUMS`, checked by `sha256sum --check SHA256SUMS`), or the distroless image `ghcr.io/naharoo/ostrel:X.Y.Z` for linux/amd64 and linux/arm64 (user 65532, entrypoint `/usr/local/bin/ostrel`, default command `serve`, ports 7700 7710 7790 9090 exposed, no shell, runs with a read-only root filesystem). There is no `latest` tag: pin the version. A release binary reports `"features":{"profiling":false,"test_clock":false}` in `ostrel version`; a binary with either on is not a release.
3. **Migrate before every rollout, once.** `ostrel migrate --config <file>` initialises or upgrades the Backend's layout, is idempotent, exits 0. Run it as one run to completion per new version, before any node of that version starts, as a separate one-shot step. Never once per node, per restart or as a pre-start step of every node: a node refuses to start on a layout older than it requires (the message says to run `ostrel migrate`) or newer than it supports.
4. **One config file, read once.** The YAML file plus the built-in defaults; read at startup only; every change is a rolling restart. Secrets are never in it: `foo_env` (an environment variable name) or `foo_file` (a path), exactly one. Logging is set by the global CLI flags `--log-format json|text` and `--log-level`, not by the YAML. Run `ostrel config check --config <file>` before applying any config (in CI, and optionally as an init container); `--with-backend` also reaches the Backend, `--no-secrets` skips resolving the references.
5. **Listener roles are fixed, ports are configurable** (matrix below).
6. **Probes** on the ops port: liveness `/livez`, readiness `/readyz`.
7. **Graceful drain** and a termination grace that covers it (below).
8. **TLS from disk** on data listeners only (below).
9. **Backend requirements** (below), including the ACL.
10. **Scale on load and keep a floor.** The example's HPA scales on CPU (target 70 %, 3 to 10 replicas), its PodDisruptionBudget lets one node be unavailable at a time, and its rollout strategy keeps old nodes serving while a new one starts (`maxUnavailable: 0`). That is the example's sensible default, not a rule of the product; the product-level facts are that nodes are interchangeable and that a node needs at least two CPUs (the runtime has as many workers as the process has CPUs, a container's CPU limit counts; on one worker a single blocking housekeeping kind stops all the others).
11. **Proxies in the path** must not impose a request timeout shorter than `caps.max_timeout` (4 h default: calls legitimately run for hours), and idle timeouts must exceed the keepalive intervals.

## Port and exposure matrix

| Port | Role | Who may reach it | TLS |
|---|---|---|---|
| 7700 | gRPC data listener (SDKs; also `/oauth2/token` and `/.well-known/*` when `serve_oauth`) | Callers and Responders | `tls` key on the listener, or a mesh |
| 7710 | HTTP+SSE data listener | HTTP Callers, typically behind an ingress or load balancer | `tls` key, or terminate at the ingress |
| 7790 | control: Admin API, UI at `/ui/`, MCP at `/mcp`, token endpoint | operators only (internal) | **always plaintext**: no `tls` key exists for it |
| 9090 | ops: `/livez`, `/readyz`, `/metrics`, `/prestop?seconds=N` | probes and Prometheus only (internal) | **always plaintext**, no authentication |

Ports are configurable under `serve` (`listeners[].bind`, `control.bind`, `ops.bind`); `ostrel dev` without a config file uses the built-in loopback ports (7700, 7710, 7790, 9090); with a config file it accepts any loopback bind and refuses a non-loopback one (`--control-bind` and `--data-bind` are the only way off loopback). Which ops a data listener serves is decided by visibility labels: an op's `expose` meets the listener's `expose`. The control and ops ports are not exposed to the internet and are not encrypted by Ostrel: keep them network-internal, or put a TLS-terminating proxy in front of the control port when people reach the UI from outside the cluster (the UI's session cookie is `Secure` and `__Host-` prefixed only over https, and `control.public_url` must be https unless its host is loopback).

## Probes, termination grace and drain

- `GET /livez` is 200 while the process event loop answers and never depends on the Backend, so a Backend outage does not make the platform kill every node.
- `GET /readyz` is 200 only when the Backend answers (a `now()` call succeeded within the last 5 s), contracts have loaded at least once, signing keys are loaded, config is valid and the node is not draining; otherwise 503 with a JSON body listing the failing checks. The example probes every 2 s (readiness) and 10 s (liveness).
- **On SIGTERM** (or SIGINT) a node: (1) marks itself not ready at once; (2) after `node.ready_grace` (0 s default) stops accepting new connections on data listeners; (3) sends HTTP/2 GOAWAY on gRPC connections, `GoAway{DRAINING}` to Responder Sessions (they resume elsewhere keeping in-flight work), a `Moved` frame to Callers of request-response calls (they re-attach transparently), an `event: reconnect` to SSE consumers following a request-response call or a Broadcast, and answers a synchronous HTTP request still waiting `202 Accepted` with its `Location`; (4) ends streaming calls on the node with `STREAM_INTERRUPTED` after `node.stream_drain_grace` (5 s); (5) waits until connections close or `node.drain_timeout` (30 s) runs out and cuts the rest; (6) stops reapers, gives its lease up within `node.shutdown_grace` (5 s) and exits 0.
- **In-flight unary calls are not affected** by a rolling restart: their state is in the Backend. A caller with no idempotency key sees `UNAVAILABLE` with `executed: UNKNOWN` for a call whose stream broke before the node accepted it (the node may have admitted it, and the SDK does not repeat it for the caller): give such ops an idempotency key, or read the call back.
- **Termination grace.** The platform must grant at least `node.drain_timeout` + the larger of 5 s and `node.shutdown_grace` + `node.ready_grace` (when above 0) + any pre-stop wait. With the defaults and the example's 5 s pre-stop wait that is 30 + 5 + 5 = 40 s; the example sets 45 s for room. Raising any of these raises the grace.
- **Taking a node out of the load balancer before it stops.** Kubernetes: a `preStop` hook that waits 5 s, by `httpGet` of the ops port's `/prestop?seconds=5`, which answers 200 after that many seconds (0 to 60; works on every version; the image has no shell to sleep in and the native `sleep` hook action needs Kubernetes 1.30). Platforms with no pre-stop hook (ECS, systemd, plain containers) use `node.ready_grace`, the in-process way to keep accepting briefly after turning not-ready. The wait spares Callers a reconnect to a node that is about to stop; it is not what keeps their calls (without it a Caller that connects in the moment before the Service withdraws the node waits 10 s for the connection, and the SDK attaches to the call again on a new connection).
- **A Responder's move to another node is not instant.** Registrations stay leased, so a call admitted while the Responder is away is queued; an op that declares no `wait_for_responder` waits only `housekeeping.claim_grace` (5 s) and then ends `OVERLOADED` with `executed: NO`, which is safe to repeat. A Responder reopens its session at once after a `GoAway`; an attempt no node answers is given up after 2 s, then 4 s, 8 s and 10 s. To ride through a rolling restart: declare `wait_for_responder` on the ops (longer than the longest such gap), or `retry.max_attempts` above one with `OVERLOADED` in `retry_on`, or run at least two Responders per group (which only helps while their sessions are on different nodes).
- A signal that arrives in the very first moments of start-up (before the handlers are installed) is dropped by the kernel for the first process of a container and the container ends only at the end of its grace period by SIGKILL, with nothing taken; this is why a node installs its handlers before reading config or connecting to the Backend.

## TLS and certificate rotation

- A data listener (gRPC or HTTP) with `tls: { cert_file, key_file }` terminates TLS itself (ALPN h2 and http/1.1; no client certificate is asked; mTLS client authentication is out of scope). Without `tls` the listener serves plaintext, as behind a mesh or an ingress that terminates TLS before Ostrel.
- Both files are reread every 5 seconds on the node's clock. A renewed certificate (a rotated Kubernetes secret, for one) is served to new connections without a restart; open connections are untouched. Replace the two files together, as a symlink swap does: a pair that does not match, or a file that cannot be read, is warned about once and the certificate in use stays.
- An unusable certificate or key at start-up is refused, naming its key.
- Clients: SDKs trust system roots by default; for a private CA set `OSTREL_TLS_CA_FILE` (reread on the SDK's own clock).
- The control and ops ports have no TLS. Redis TLS is separate: `backend.redis.tls` (see the configuration reference).

## Backend requirements: Redis, Valkey or Postgres

Choose: `memory` (exactly one replica, state lost on restart; dev, tests, single-box installs), `redis` (N replicas, survives node restarts, survives a Backend restart per your Redis durability) or `postgres` (N replicas, a durable database). All three pass the same conformance suite. Ostrel does not deploy Redis or Postgres.

**Supported deployments.** Redis OSS 7.0 or later, or Valkey 7.2 or later, as one primary with replicas or as a Sentinel-managed set. **Redis Cluster is not supported.** TLS and ACL users are.

**`maxmemory-policy noeviction`.** A node reads the policy with `CONFIG GET` as it connects and refuses to start on any other: an evicted key is a call or a registration that silently never existed. Where the node's user may not run `CONFIG` (a managed Redis), it cannot read the policy, warns and starts: **set `noeviction` yourself** in the service's parameter group. A full Redis with `noeviction` refuses writes, so watch `used_memory` against `maxmemory` while ramping up.

**ACL.** Redis checks the commands a script calls against the user's ACL, so the node's user needs every command the scripts use. The recommended rule (`PREFIX` is `backend.redis.key_prefix`, `ostrel:` by default):

```text
on >password ~PREFIX* &PREFIX* +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get
```

`&PREFIX*` is what lets the user publish and subscribe on Redis 7; without it scripts or pub/sub fail on a restricted (managed) Redis user. `+config|get` is the optional grant the policy check uses. The project's Backend conformance suite runs as a user with exactly this rule on Redis 7.0; it is not run on Valkey or with another prefix, so try it on your own Redis with `ostrel migrate` and a call before relying on it.

**Persistence is your choice.** The recommendation is AOF with `appendfsync everysec`. Without persistence a Redis that restarts loses every call, registration and dedup record; with it, at most what the last second held. The example Redis runs `--save "" --appendonly no`: an example, not a production Redis.

**Connections.** Each node opens `backend.redis.pool_size` command connections (16) and `backend.redis.pubsub_connections` notification connections (1), and gives up on a command after `backend.redis.command_timeout` (2 s). A dropped connection is replaced on next use; a notification connection that stops answering a `PING` sent every `command_timeout` is reopened. A primary lost without closing its connections is left by each node after one `command_timeout` per connection. Size the server's `maxclients` for nodes × (`pool_size` + `pubsub_connections`).

**Standalone or Sentinel.** Two shapes are built and tested:

1. A fixed address that follows the primary: `mode: standalone` with a URL that a Kubernetes Service, a proxy or a DNS name moves to the promoted replica. A Service does not reset established connections when its endpoint changes, so expect the node's connection to be left after `command_timeout`.
2. Sentinel: `mode: sentinel` with `sentinel.master_name` and `sentinel.nodes`; replaced connections go through the Sentinels, which name the current primary. Tested with three Sentinels (quorum 2, `down-after-milliseconds` 1000, `failover-timeout` 3000): the nodes find the promoted replica about 2.5 s after the primary is lost. Longer Sentinel timings lengthen the outage: try yours in staging.

**Managed services (ElastiCache, Memorystore, self-hosted Valkey).** A managed Redis or Valkey is fine when it meets the above: version at least Redis 7.0 or Valkey 7.2; not in cluster mode; `maxmemory-policy noeviction` set in its parameter group (the node cannot always check it); persistence set as you choose; an ACL user as above (a managed offering may give you its own mechanism; verify `ostrel migrate` and one call under that user); TLS on (`rediss://` or `backend.redis.tls.enabled`, with `ca_file` when the service's CA is private); a failover endpoint that moves to the promoted replica (standalone mode with that address) or Sentinel. Ostrel supports exactly two Redis shapes (standalone behind an address that follows the primary, or Sentinel).

**ElastiCache for Redis or Valkey** (cluster mode disabled) offers a primary endpoint and no client-visible Sentinel: use `mode: standalone` with the replication group's primary endpoint and let the service's failover move that address. The project's AWS benchmark environment (`deploy/bench/aws/`) runs exactly this: a Valkey replication group, the URL `rediss://<user>:<password>@<primary endpoint>:6379` taken from a secret, no `ca_file` (AWS's public CA is among the system roots), `maxmemory-policy noeviction` set in the parameter group, and two expected start-up warnings per node, one of them that the node cannot verify `noeviction` because ElastiCache refuses `CONFIG GET`. For another managed service, whether it offers a Sentinel interface or only a primary endpoint is that service's documentation: ask the user which they have before writing `backend.redis`. Which parameter names and ACL syntax a given managed service offers is that service's documentation, not Ostrel's: the project tests plain Redis and Valkey-compatible semantics, and the mapping to a managed service is the operator's to verify.

**What a failover loses** (replication is asynchronous): a call whose writes were replicated survives; a call whose writes were not replicated is gone (callers are never given a result for it; a repeat with the same idempotency key can run it a second time); a partially replicated call resumes from its last replicated state (the handler that ran may run again; `RESPONDER_LOST` or redelivery). `min-replicas-to-write` and AOF narrow the window. See `operations.md`.

**Postgres.** PostgreSQL 15 or later, one primary; a node refuses an older server, naming the version it found. The adapter needs plain SQL, PL/pgSQL and `LISTEN`/`NOTIFY` only — no superuser, no extension — so managed Postgres (RDS, Cloud SQL and the like) works. Everything lives in one schema per deployment (`backend.postgres.schema`, default `ostrel`); the serving role needs `LOGIN` and ownership of (or usage on) that schema and **nothing on the database** (an administrator runs `CREATE SCHEMA ostrel AUTHORIZATION <serving-role>` first, or `ostrel migrate` runs as a role that may hold `CREATE` on the database). Each node opens `backend.postgres.pool_size` command connections (16) plus `backend.postgres.notifications.connections` `LISTEN` connections (1, up to 16): size `max_connections` for nodes × (`pool_size` + listen connections), plus the migrate Job and your own tooling. For failover give the URL several hosts with `target_session_attrs=read-write`; what a failover loses is the same story as for Redis above, and **synchronous replication** (`synchronous_commit` with `synchronous_standby_names`, configured on the server) narrows the window. TLS is on when `backend.postgres.tls.enabled` or the URL's `sslmode` is `require`/`verify-ca`/`verify-full` (`prefer` and `allow` are refused so nothing falls back to plaintext); `tls.ca_file` replaces the system roots when the service's CA is private, and it — like every other `tls.*` key — requires `tls.enabled: true`, so a private CA beside a URL-only `sslmode` is refused by `config check`. **Through a transaction pooler** (PgBouncer 1.21+ in transaction mode with `max_prepared_statements` above zero — the only supported pooler, and required: the adapter prepares each function once per connection, so an older PgBouncer or a zero fails the calls): every command path works, but `LISTEN` needs a session, so switch notifications off (`backend.postgres.notifications.enabled: false` and set `housekeeping.poll_interval` to about 100 ms) or give the listen connections a direct URL past the pooler (`notifications.url_env|url_file`). Autovacuum matters on the hot tables (calls, invocations, expiry entries churn on every call): watch `n_dead_tup` in `pg_stat_user_tables` and lower per-table `autovacuum_vacuum_scale_factor` if vacuum lags. The project's AWS bench environment (`deploy/bench/aws/`) carries an optional RDS for PostgreSQL with durable defaults and TLS forced by its parameter group — its nodes set `tls.insecure_skip_verify`, a bench-rig-only stance: never copy that into a production config.

## Sizing honesty

- Redis, not the nodes, is the limit of a cluster: every state change is a Lua script on one Redis thread. At 64 calls in flight on the project's benchmark rig a call cost 10 to 11 script calls and 0.64 to 0.85 ms of Redis script time, with Redis near one core. **That is a measurement on that rig, not a capacity plan.** Measure your own workload.
- No figure for the memory a call holds in Redis was measured: size memory from your payloads and from how long `defaults.op_policy.result_retention` and op timeouts keep them, and watch `used_memory` against `maxmemory`.
- An idle node on the benchmark machine (a laptop's Docker VM, 12 CPUs) with Redis, one listener and nothing calling used a median of 28 to 30 MiB and 0.3 % of one CPU; that is the cost of its Redis connections and housekeeping, not a sizing. A node under load is a different measurement.
- The example requests 250m CPU and 128Mi memory with a 512Mi memory limit and sets no CPU limit: a node needs at least two CPUs of runtime parallelism, so do not set a CPU limit below two.
- Release binaries are 27 MB (aarch64) and 31 MB (x86_64); the image is 29.6 MB.

## Service meshes, ingresses and load balancers

- Linkerd balances HTTP/2 per stream: each call is its own stream, while a Responder's Session stays pinned to one node by design.
- No proxy or ingress may impose a request timeout shorter than the largest op timeout (`caps.max_timeout`); idle timeouts must exceed the keepalive intervals (gRPC PING every 20 s with a 10 s timeout; SSE comment every 15 s; application `Keepalive` frames every 30 s on open call streams, so SDKs detect a dead node end-to-end even behind a proxy that terminates HTTP/2 pings).
- Behind a trusted proxy set `listeners[].trusted_proxies` (and `control.trusted_proxies`) so the client address in audit, logs and the token endpoint's per-IP limit is the real one.

## The eight example manifests, one by one

The example directory holds eight files for trying Ostrel. They are the Kubernetes objects of the product and nothing else: no StatefulSet, DaemonSet, CronJob or Helm chart. Apply order is the file-name order, except that the secret file is a template and the migrate Job is awaited before the nodes are applied.

1. **`00-namespace.yaml`**: namespace `ostrel`. Change the name to suit; every other file names it.
2. **`10-redis.yaml`**: one Redis pod (a stock alpine Redis image, `--save "" --appendonly no`, `Recreate`, no password, no replica) and its Service `ostrel-redis:6379`, annotated `ostrel.io/example-only`. **Not for production.** Replace with a managed or operator-run Redis/Valkey and point `OSTREL_REDIS_URL` at it.
3. **`secret.yaml.example`**: the template of Secret `ostrel-secrets` (the `.example` extension keeps `kubectl apply -f dir/` from applying it: copy, fill in, apply). Holds `OSTREL_SIGNING_KEYS` (the output of `ostrel keygen --kind signing --alg ES256`, wrapped as `{"keys": [...]}`), `OSTREL_COOKIE_KEY` (at least 32 random bytes sealing the UI session cookie, e.g. `openssl rand -base64 48`), `OSTREL_UI_CLIENT_SECRET` (the secret your identity provider gave the UI client) and `OSTREL_REDIS_URL` (with password and `rediss://` when TLS). The clients' hashes are not here: they are in the ConfigMap. In production source these from your secret manager (External Secrets, CSI driver, sealed secrets) rather than a file in git.
4. **`20-configmap.yaml`**: ConfigMap `ostrel-config` with `ostrel.yaml`: cluster `example`, Redis from `OSTREL_REDIS_URL`, two data listeners (`internal` gRPC 7700 with `serve_oauth`, `public` HTTP 7710), the control port with `public_url` and the cookie key, the ops port, `auth.client` with two clients sharing the **published** secret `example-secret` (hash in the file), a control issuer for Ostrel's own tokens plus a `corp` identity provider for the UI, roles (`example-admin` is an admin; `groups` claims `ostrel-admins`/`ostrel-operators`; any `email` is a viewer), `auth.control.ui`, and `authz` defaults `"true"` (every client may call and serve every op). Annotated `ostrel.io/example-only`. Production changes: give each client its own secret or use federation; name real operators; set `authz` defaults to `"false"`; set your real issuer, `public_url` and IdP.
5. **`30-migrate-job.yaml`**: Job `ostrel-migrate`: the same image, `args: ["migrate", "--config", "/etc/ostrel/ostrel.yaml"]`, the same Secret and ConfigMap, non-root user 65532, read-only root filesystem, all capabilities dropped, `backoffLimit: 4`, `ttlSecondsAfterFinished: 3600`. The manifest (`restartPolicy: OnFailure`; it mounts only the ConfigMap, no listener certificate files: `migrate` and `config check` load no listener certificates, only `serve` does, so they run without the cert files):

```yaml
# Run before each rollout of 40-node.yaml: `kubectl wait --for=condition=complete job/ostrel-migrate`.
# Delete the finished Job before applying it again; a Job's pod template cannot change.
apiVersion: batch/v1
kind: Job
metadata:
  name: ostrel-migrate
  namespace: ostrel
spec:
  backoffLimit: 4
  ttlSecondsAfterFinished: 3600
  template:
    metadata:
      labels: { app.kubernetes.io/name: ostrel-migrate }
    spec:
      restartPolicy: OnFailure
      automountServiceAccountToken: false
      securityContext: { runAsNonRoot: true, runAsUser: 65532, seccompProfile: { type: RuntimeDefault } }
      containers:
        - name: ostrel
          image: ghcr.io/naharoo/ostrel:<the deployed version>
          imagePullPolicy: IfNotPresent
          args: ["migrate", "--config", "/etc/ostrel/ostrel.yaml"]
          envFrom:
            - secretRef: { name: ostrel-secrets }
          volumeMounts:
            - { name: config, mountPath: /etc/ostrel, readOnly: true }
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities: { drop: ["ALL"] }
          resources:
            requests: { cpu: 50m, memory: 64Mi }
      volumes:
        - name: config
          configMap: { name: ostrel-config }
```

Run before each rollout: `kubectl delete job ostrel-migrate --ignore-not-found`, apply it, `kubectl wait --for=condition=complete job/ostrel-migrate`, then apply the nodes. Applying the whole directory again does not migrate (a Job's pod template cannot change: the Job apply is refused while the nodes' apply goes on and they roll without the migration; the new nodes then refuse to start and the old ones keep serving thanks to `maxUnavailable: 0`, which a migrate and a second rollout repair).
6. **`40-node.yaml`**: Deployment `ostrel`, no `replicas` (the HPA owns the count; an apply that names one resets it), `RollingUpdate` with `maxUnavailable: 0`, `maxSurge: 1`, `terminationGracePeriodSeconds: 45`, no service-account token mounted, non-root, `seccompProfile: RuntimeDefault`, `serve --config`, `preStop` an `httpGet` of `/prestop?seconds=5` on the named port `ops`, four named ports, `envFrom` the Secret, readiness `/readyz` every 2 s, liveness `/livez` every 10 s, the ConfigMap mounted read-only at `/etc/ostrel`, read-only root filesystem, capabilities dropped, requests 250m CPU / 128Mi, memory limit 512Mi. Production changes: pin the image to your exact version, size requests from measurement, no CPU limit below two CPUs, add TLS volumes if a listener terminates TLS, add `tls` to data listeners, keep the grace period ≥ the drain sum.
7. **`50-services.yaml`**: four Services selecting the pods, one per exposure: `ostrel-internal` (7700), `ostrel-public` (7710; put an ingress in front), `ostrel-control` (7790; internal), `ostrel-ops` (9090; scraped by Prometheus). Keep control and ops inside the cluster.
8. **`60-disruption-and-scaling.yaml`**: PodDisruptionBudget (`maxUnavailable: 1`) and HorizontalPodAutoscaler (CPU target 70 %, 3 to 10 replicas; needs the metrics API; without one the HPA never raises the count and you scale by hand).

### From the example to production

1. Give each client its own secret (`ostrel secret hash` reads the secret on stdin and prints the argon2id hash for `auth.client.clients[].methods.client_secret.hash`; keep the secret with whatever hands it to the client) or use federation (no secret).
2. Name your operators in `auth.control.roles`, or drop `example-admin` and use your own issuer for the control port.
3. Replace `auth.authz.default_call` and `default_serve` with rules naming who may call and serve what, or `"false"` and grant per op.
4. Remove the `ostrel.io/example-only` annotations once nothing in them is an example.
5. Replace the example Redis; set `noeviction`, persistence, ACL, TLS.
6. Pin the image; do not use floating tags (there is none).
7. Set `observability.otlp`, scrape `ostrel-ops`, add the alerts from `operations.md`.
8. Run `ostrel config check --config ostrel.yaml` in CI before applying the ConfigMap.

## Non-Kubernetes mappings (untested by the project)

**The project tests Kubernetes only.** Everything in this section is derived from the invariants above and is the operator's to verify, in staging, before production. Present it that way.

| Invariant | ECS (derived) | EC2 / VM with systemd (derived) | Container on a VM (derived) |
|---|---|---|---|
| One image/binary | task definition using `ghcr.io/naharoo/ostrel:X.Y.Z` (or a mirror), command `serve --config /etc/ostrel/ostrel.yaml` | binary at `/usr/local/bin/ostrel`, checked against `SHA256SUMS`, run by a unit as an unprivileged user | `docker run` / compose with the image |
| Migrate once per version | a separate one-off task (`RunTask`) from the same task definition with command `migrate`, awaited to exit code 0 in the deploy pipeline before the service is updated; never a container dependency of every task | a separate one-shot unit or deploy-tool step on one host that runs `ostrel migrate` once per new version before any node restarts; never `ExecStartPre` on every node | `docker run --rm IMAGE migrate --config ...` once per version in the deploy script, before the rollout |
| Config file | mount from a config volume/EFS or bake into a derived image; `--config` points at it | `/etc/ostrel/ostrel.yaml` managed by your config tool; run `ostrel config check` in the pipeline | bind-mount read-only |
| Secrets | task-definition secrets injected as environment variables from Secrets Manager or Parameter Store (names match the `*_env` keys) | `EnvironmentFile=` with mode 0600 or `*_file` paths readable only by the service user | `--env-file` with restricted mode, or secret files |
| Logging | stdout (`--log-format json`), shipped by your log driver | journald (`--log-format json` or `text`) | container log driver |
| Listeners | container ports 7700/7710 behind a load balancer (target groups; use the HTTP target group for 7710 and a gRPC/HTTP/2-capable one for 7700 when the load balancer terminates TLS); 7790/9090 not published outside the VPC | bind to the host's address; firewall 7790/9090 to the operations network | publish 7700/7710 only as needed |
| Liveness / readiness | the image has no shell, so a container-level command health check is not available, and on ECS behind an ALB the target-group health check is also the one that replaces tasks, with no separate outside check. Kubernetes keeps liveness (`/livez`, never depends on the Backend) and readiness (`/readyz`) separate by design; here a target group on `/readyz` necessarily also cycles tasks, so a Redis outage can cycle every task. State that trade-off to the operator: a target group on `/livez` keeps tasks but routes to a node that is not ready, one on `/readyz` routes correctly but can cycle all; with `/readyz`, set generous unhealthy thresholds and a health-check grace period (derived from the invariants, untested by the project; the exact AWS behaviour is the operator's to verify) | external load-balancer check on `/readyz` for routing only; restarts decided on `/livez` over HTTP from outside; systemd `Restart=on-failure` handles crashes | load-balancer HTTP check on `/readyz` for routing; replacement decisions on `/livez` over HTTP; no exec check (no shell in the image) |
| Drain | `stopTimeout` covering the drain sum (the platform may cap it; verify); set `node.ready_grace` to cover the load balancer's deregistration lag, since there is no pre-stop hook | `TimeoutStopSec` covering the drain sum; `node.ready_grace` instead of a pre-stop wait; stop nodes one at a time | `--stop-timeout` covering the drain sum; `node.ready_grace` |
| Scale / floor | service autoscaling on CPU, minimum several tasks; rolling deployment with minimum healthy 100 % and maximum 150 % (the shape of `maxUnavailable: 0`, `maxSurge`) | an instance group behind a load balancer; roll one node at a time | at least two nodes |
| Redis | ElastiCache for Redis or Valkey (not cluster mode), `noeviction` in the parameter group, TLS, ACL user as above, Multi-AZ failover endpoint (standalone mode) or Sentinel you run | same | same |
| Time sync | managed by the platform; verify NTP on EC2/VMs | `chrony` or `systemd-timesyncd` | host NTP |
| Key rotation | restart tasks in rolling fashion with the new Secrets version, three times for a signing key | restart nodes one at a time three times | same |

Derivation steps for any other platform: (1) one-shot migrate step per version before the rollout; (2) a rolling restart that never removes more than the capacity you can lose and waits for `/readyz` on the new node before touching the next; (3) a stop timeout covering the drain sum and `node.ready_grace` to bridge load-balancer lag; (4) secrets as environment variables or files; (5) data ports exposed as needed, control and ops internal; (6) time sync; (7) a Backend meeting the requirements above.
