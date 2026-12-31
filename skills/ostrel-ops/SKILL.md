---
name: ostrel-ops
description: "Deploy, configure, upgrade and operate an Ostrel RPC gateway cluster: Kubernetes or any platform (ECS, EC2, VMs), node YAML configuration, Redis/Valkey or Postgres Backend requirements, auth and federation setup, TLS, observability, migrations, day-2 operations with ostrel ctl. Use when installing Ostrel, writing its config, choosing its Backend, or troubleshooting a running cluster."
license: Apache-2.0
metadata:
  version: "0.3.0"
  author: naharoo
---

# Ostrel operations: deploy, configure, upgrade, operate

Ostrel is an RPC gateway. **Callers** invoke operations (**ops**) by name; **Responders** serve them; Ostrel sits between them, enforces the contract and policy, and keeps every piece of shared state in a pluggable **Backend**. It ships as one stateless binary, `ostrel`: every node of a cluster is identical (data listeners, control port, ops port, housekeeping), so capacity is added by adding replicas and any node can die without losing a unary call, because call state lives in the Backend.

**Written for Ostrel v0.3.0.**

Before you advise, check what is deployed: `ostrel version` (binary version, Gateway protocol versions, SDK window, build features), or the image tag. On a mismatch the docs of the version the cluster runs NOW (the deployed one, not an upgrade target) win over this skill: fetch `docs/spec/07-configuration.md`, `docs/guide/deployment.md` and `docs/guide/operations.md` from github.com/naharoo/ostrel at the tag of that deployed version. The pinned tag note: the files of the version this skill was written for are at
`https://raw.githubusercontent.com/naharoo/ostrel/v0.3.0/docs/guide/deployment.md`
(and likewise for the other paths); replace the tag for another version. A key or default in the references may differ in another version.

## Safety rule (read first)

You generate manifests, configuration and verification steps. You may run **read-only** checks freely: `ostrel version`, `ostrel config check`, `kubectl get/describe/logs`, `ostrel ctl ... list/get/whoami`. **Ask the user before any mutation of a live system**, and say exactly what will change:

- `kubectl apply/delete/rollout/scale` and any other write to a cluster;
- `ostrel migrate` against a shared Backend (it changes the Backend's layout for every node);
- `ostrel contract push`, `ostrel ctl calls cancel`, `calls cancel-bulk`, `registrations deregister`, `contracts delete`;
- creating, rotating or reading secrets, and any change to signing keys or payload master keys.

Never put a secret value in a file you write or in your answer. Secrets are referenced by `*_env` (an environment variable name) or `*_file` (a path). `ostrel keygen` (prints key material) and `ostrel secret hash` (reads a secret on stdin) are not in the run-freely list: tell the user to run them themselves or pipe the output straight into their secret store, so no key material or secret lands in this transcript.

## Ask before you start

1. Where does it run: laptop/test, one box, or a production cluster? On what platform (Kubernetes is the one the project tests)?
2. Production: which Backend — Redis or Valkey (managed or self-run, standalone or Sentinel, TLS, persistence; Redis Cluster is not supported), or PostgreSQL (15 or later, one primary; direct or through PgBouncer 1.21+ in transaction mode with `max_prepared_statements` above zero, the only supported pooler)?
3. Who calls and who serves: workloads on Kubernetes (federation with service-account tokens), CI jobs (OIDC), partners (private-key JWT), browsers/users (user tokens)? Which listeners must be public?
4. Who operates the cluster, and which identity issuer (OIDC) do they sign in with (UI, `ostrel ctl`)?
5. Observability stack (OTLP collector, Prometheus) and TLS termination (Ostrel itself, mesh, or ingress).
6. The version to pin (there is no `latest` image tag).

## Pick the deployment shape

| Shape | Command | Backend | Use for |
|---|---|---|---|
| Dev | `ostrel dev` | in-memory (forced) | a laptop; permissive auth, UI without login, loopback only, loud banner. Reachable only through this subcommand, never through config |
| Single node | `ostrel serve --config /etc/ostrel/ostrel.yaml` | `memory` | staging box, appliance install; losing in-flight state on restart is acceptable. **Exactly one replica**: a second replica would be a second, unrelated cluster (the node logs a warning at start and every ten minutes) |
| Cluster | N replicas of `ostrel serve` + one `ostrel migrate` per version | `redis` (standalone or Sentinel) or `postgres` (PostgreSQL 15+) | production |

The three adapters pass the same conformance suite, so semantics never differ, only durability and multi-node reach. Ostrel does not deploy Redis or Postgres for you.

Default ports (configurable under `serve`; `ostrel dev` uses the built-in ports only when no config file is given, and accepts any loopback bind but refuses a non-loopback one): 7700 gRPC data (SDKs; also `/oauth2/token`, `/.well-known/*`), 7710 HTTP+SSE data, 7790 control (Admin API, UI, MCP; served only when `auth.control` is configured, otherwise the node logs a warning and serves no control port), 9090 ops (`/livez`, `/readyz`, `/metrics`, `/prestop`).

## Deployment invariants (true on every platform)

Each is stated here and explained in `references/deployment.md`.

1. **Stateless nodes.** All shared state is in the Backend; every node runs the reapers that recover a dead peer's work. Scale by identical replicas. Call-state correctness does not depend on a node's clock (the Backend supplies the time), but token checks (`exp`/`nbf`/`iat`, 30 s leeway) and key-rotation timing run on the node's clock: keep normal time sync (NTP). The example takes one node down at a time (PDB `maxUnavailable: 1`, HPA floor of 3 replicas): a sensible default, not a rule.
2. **One binary.** Static musl binary (`ostrel-x86_64-unknown-linux-musl`, `ostrel-aarch64-unknown-linux-musl`, with `SHA256SUMS`) or the distroless image `ghcr.io/naharoo/ostrel:X.Y.Z` (linux/amd64 and arm64, user 65532, entrypoint `/usr/local/bin/ostrel`, default command `serve`, no shell). Pin the version.
3. **Migrate before every rollout, once.** `ostrel migrate --config <file>` initialises or upgrades the Backend layout, is idempotent, exits 0. One run to completion per new version, before any node of that version starts, never once per node. A node refuses to start on a layout older than it requires or newer than it supports.
4. **One config file, read once.** YAML, read at startup only; every change is a rolling restart. Secrets never in it: a field `foo` is given as `foo_env` or `foo_file`, exactly one. Logging is not in the YAML: it is set by the global CLI flags `--log-format json|text` (default json) and `--log-level`; `--config` defaults to `/etc/ostrel/ostrel.yaml`. Run `ostrel config check --config <file>` before applying.
5. **Listener roles are fixed, ports are not.** 7700 and 7710 are exposed to Callers/Responders; 7790 and 9090 are internal only. `tls` is a key of the **data listeners only**: the control port and the ops port are always plaintext, so keep them network-internal or behind a TLS-terminating proxy.
6. **Probes.** Liveness `/livez` (never depends on the Backend), readiness `/readyz` (200 only when the Backend answers, contracts are loaded, keys are present and the node is not draining), both on the ops port.
7. **Graceful drain.** SIGTERM turns `/readyz` to 503 and moves connections, Sessions and Callers elsewhere; unary calls are unaffected, streaming calls on the node end `STREAM_INTERRUPTED`. The platform's termination grace must cover `node.drain_timeout` (30 s) + the larger of 5 s and `node.shutdown_grace` (5 s default) + `node.ready_grace` (0 s default) + any pre-stop wait. The example: 30 + 5 + a 5 s pre-stop wait, with room, is 45 s. Where there is no pre-stop hook (ECS, systemd), set `node.ready_grace` instead: the node marks itself not ready and keeps accepting for that long. Kubernetes' pre-stop wait is the ops port's `/prestop?seconds=N` (0 to 60), which exists because the image has no shell and the native `sleep` action needs Kubernetes 1.30.
8. **TLS from disk.** A data listener with `tls: {cert_file, key_file}` terminates TLS and rereads both files every 5 s; replace the two files together (a symlink swap does). Omit `tls` where a mesh or load balancer terminates it.
9. **Backend requirements.** Redis: Redis OSS 7.0+ or Valkey 7.2+, standalone or Sentinel; Redis Cluster unsupported; `maxmemory-policy noeviction` (a node refuses to start on another policy where it can read it); AOF with `appendfsync everysec` recommended. The node's Redis user needs the recommended ACL: `on >password ~PREFIX* &PREFIX* +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config|get`, with `PREFIX` = `backend.redis.key_prefix` (default `ostrel:`); `&PREFIX*` is what permits pub/sub on Redis 7, and a restricted managed-Redis user without it fails on scripts or pub/sub. Postgres: PostgreSQL 15 or later, one primary (a multi-host URL with `target_session_attrs=read-write` rides a failover); a serving role that owns the deployment's schema (`backend.postgres.schema`, default `ostrel`) and holds nothing on the database; no superuser and no extension needed. Behind a transaction pooler (PgBouncer 1.21+ in transaction mode, `max_prepared_statements` above zero) switch notifications off (`backend.postgres.notifications.enabled: false`, then set `housekeeping.poll_interval` to about 100 ms) or give the 1–16 `LISTEN` connections a direct URL past the pooler (`backend.postgres.notifications.url_env|url_file`).
10. **Proxies** in the path must not time requests out below `caps.max_timeout` (default 4 h; calls legitimately run for hours), and idle timeouts must exceed keepalive intervals. A node needs at least two CPUs (a container CPU limit counts).

## The worked Kubernetes shape

The project tests Kubernetes (example manifests, a `kind` acceptance). Objects, in apply order: Namespace; Secret (`ostrel-secrets`: signing keys, Redis URL, cookie key, UI OIDC secret); ConfigMap (`ostrel-config`, mounted at `/etc/ostrel/ostrel.yaml`); migrate Job; Deployment + Services; PodDisruptionBudget + HPA. There is no Helm chart, StatefulSet, DaemonSet or CronJob. Full walk-through of the eight example files: `references/deployment.md`.

Shape of the node Deployment (abridged):

```yaml
spec:
  # no `replicas`: the HPA owns the count
  strategy: { type: RollingUpdate, rollingUpdate: { maxUnavailable: 0, maxSurge: 1 } }
  template:
    spec:
      terminationGracePeriodSeconds: 45
      automountServiceAccountToken: false
      securityContext: { runAsNonRoot: true, runAsUser: 65532, seccompProfile: { type: RuntimeDefault } }
      containers:
        - name: ostrel
          image: ghcr.io/naharoo/ostrel:X.Y.Z
          args: ["serve", "--config", "/etc/ostrel/ostrel.yaml"]
          lifecycle: { preStop: { httpGet: { path: "/prestop?seconds=5", port: ops } } }
          ports: [{name: grpc, containerPort: 7700}, {name: http, containerPort: 7710}, {name: control, containerPort: 7790}, {name: ops, containerPort: 9090}]
          envFrom: [{ secretRef: { name: ostrel-secrets } }]
          readinessProbe: { httpGet: { path: /readyz, port: 9090 }, periodSeconds: 2 }
          livenessProbe:  { httpGet: { path: /livez,  port: 9090 }, periodSeconds: 10 }
          volumeMounts: [{ name: config, mountPath: /etc/ostrel, readOnly: true }]
          securityContext: { allowPrivilegeEscalation: false, readOnlyRootFilesystem: true, capabilities: { drop: ["ALL"] } }
```

One Service per exposure: `ostrel-internal` (7700), `ostrel-public` (7710, behind an ingress), `ostrel-control` (7790, internal), `ostrel-ops` (9090, scraped by Prometheus). PDB `maxUnavailable: 1`; HPA on CPU 70 %, 3 to 10 replicas (needs the metrics API).

Rollout order (each step is a mutation: confirm with the user): delete the finished migrate Job if present, apply the migrate Job, wait for `condition=complete`, then apply the Deployment. Applying the whole directory again does not migrate: a Job's pod template cannot change, the Job apply is refused and the nodes roll without the migration.

### From the example to production (hardening deltas)

The example files are for trying Ostrel and publish three things on purpose. Before real use:

1. **Client secrets.** The example's two clients share a published secret. Give each client its own: `ostrel secret hash` (secret on stdin) prints the argon2id hash for `auth.client.clients[].methods.client_secret.hash`; keep the secret with whatever hands it to the client. Better on Kubernetes: federation (below), no secret at all.
2. **Operators.** The example grants admin to the client `example-admin`. Name your operators in `auth.control.roles` or use your own issuer.
3. **Authorization.** The example sets `auth.authz.default_call` and `default_serve` to `"true"`. Production: `"false"` and grant per op in contracts, or write rules naming who may call and serve what.
4. **Redis.** The example Redis is one pod, no persistence, no password, `--save "" --appendonly no`. Use a managed or operator-run Redis/Valkey meeting invariant 9, with TLS and an ACL user (`references/deployment.md`).
5. Remove the `ostrel.io/example-only` annotations. Set `control.public_url` to an https address (required unless the host is loopback). Pin the image to the exact version. Replace the in-cluster `http://` issuer with the address Callers and the control port really use; add `tls` on listeners where nothing in front terminates TLS.
6. Do not set a CPU limit below 2 CPUs; keep at least the floor of replicas; keep `maxUnavailable: 0` and the PDB.

## Other platforms (untested by the project)

The project tests Kubernetes only. The mappings below are **derived from the invariants** and are the operator's to verify; present them as a derivation, not as a supported recipe. Full tables: `references/deployment.md`.

| Invariant | ECS | EC2 / VM (systemd) | Container on a VM |
|---|---|---|---|
| Migrate once per version | a one-off task from the same task definition with command `migrate`, run to completion before the service is updated; never a container dependency of every task | a separate one-shot step (a one-off systemd service, or a deploy-tool step on one host) that runs `ostrel migrate` once per new version before any node restarts; never `ExecStartPre` on every node | `docker run --rm IMAGE migrate --config ...` once per new version, before the rollout, never per container start |
| Config + secrets | file from a mounted volume/config; secrets as environment variables injected from the platform's secret store | file under `/etc/ostrel`; secrets via `EnvironmentFile=` or `*_file` paths with tight permissions | bind-mount the file; `--env-file` or secret files |
| Readiness / liveness | the image has no shell, so no container-level command health check; behind an ALB the target-group check is the replacement check, so on `/readyz` it can cycle every task during a Backend outage (the trade-off; derived, untested): prefer `/livez` if the platform lets you, otherwise set generous unhealthy thresholds | `/readyz` on the external load balancer for routing only; restart decisions on `/livez` from outside, plus the systemd restart policy for crashes | the same split, checked over HTTP from the host or an orchestrator; no exec check in the image |
| Drain | `stopTimeout` covering the drain sum above (at least 35 s); no pre-stop hook, so set `node.ready_grace` to at least the load balancer's deregistration lag | `TimeoutStopSec` covering the drain sum (at least 35 s); no pre-stop hook, so `node.ready_grace`, or take the node out of the load balancer first | `--stop-timeout` covering the drain sum (at least 35 s); `node.ready_grace` instead of a pre-stop wait |

## Configuration workflow

1. Start from the minimal cluster config below, add what the user needs, using `references/configuration.md` (every key with type, default and meaning, plus the annotated full example).
2. Secrets only through `*_env` / `*_file`; `config check` rejects keys that look like inline secrets where a reference is expected. Client secret **hashes** may be inline (a hash is not a secret).
3. `ostrel config check --config ostrel.yaml` (read-only). `--no-secrets` skips resolving the references; `--with-backend` also reaches the Backend. Warnings go to stderr and the exit code stays 0; read them.
4. Unknown keys are an error. Durations are `30s`, `15m`, `1h30m`, `250ms` (units `d h m s ms`, largest first, no spaces); sizes are `1MiB` or integer bytes.

```yaml
cluster:
  name: prod-eu

backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
    mode: sentinel
    sentinel: { master_name: ostrel, nodes: ["redis-sentinel-0:26379", "redis-sentinel-1:26379", "redis-sentinel-2:26379"] }
    tls: { enabled: true, ca_file: /etc/ostrel/redis-ca.pem }

listeners:
  - { name: internal, kind: grpc, bind: 0.0.0.0:7700, expose: [internal], require_client_auth: true, serve_oauth: true }
  - { name: public, kind: http, bind: 0.0.0.0:7710, expose: [public], require_client_auth: true }

control: { bind: 0.0.0.0:7790, ui: { enabled: false } }

auth:
  client:
    issuer: https://ostrel.internal.acme.com
    audience: ostrel-prod
    signing_keys_env: OSTREL_SIGNING_KEYS
    federation:
      - { name: k8s, issuer: "https://oidc.eks.eu-west-1.amazonaws.com/id/EXAMPLE", audience: ostrel, client_id: "claims.sub" }
  control:
    issuers:
      - { name: cluster, issuer: https://ostrel.internal.acme.com, jwks_uri: "https://ostrel.internal.acme.com/.well-known/jwks.json", audiences: [ostrel-prod], attributes: { subject: "claims.sub" } }
    roles:
      admin: "control.subject == 'ops-admin'"
  authz: { default_call: "false", default_serve: "false" }

observability:
  otlp: { endpoint: "http://otel-collector.observability:4317", protocol: grpc, sample_ratio: 0.1 }
```

Two choices keep this starting shape valid. Without an `auth.control` section a node serves **no control port at all** (it logs a warning): the `control` block alone changes nothing, so the minimal `auth.control` above trusts this cluster's own issuer and makes the client `ops-admin` an admin (register that client under `auth.client.clients`); `ctl`, the UI and MCP on 7790 exist only once it is configured. The UI is off here because a node that asks a token of its control port serves the UI by default and then requires `control.public_url`, `control.session.cookie_key_env|file` and `auth.control.ui` (below). User tokens on the public listener are a follow-up: add `auth.user.issuers[]` first, then `accept_user_auth: true` on that listener (a listener that accepts user auth with no `auth.user` issuer is refused).

Note `expose` labels: an op's `expose` meets a listener's `expose`; an internal-only op does not exist on the public listener. A listener with `require_client_auth: false` and `accept_user_auth: false` is refused (nothing could authenticate). A node that asks a token of its control port serves the UI and then requires `control.public_url`, `control.session.cookie_key_env|file` and `auth.control.ui`, or `control.ui.enabled: false`.

## Auth bootstrapping

Ostrel is its Clients' OAuth 2.0 authorization server (`POST /oauth2/token`, `client_credentials` only, on listeners with `serve_oauth` and on the control port). It signs tokens with its own keys; Callers and Responders present credentials once and refresh automatically.

- **Signing keys** (required for `auth.client`): `ostrel keygen --kind signing` (Ed25519 default; `--alg ES256` also) prints a JSON entry. The document in `OSTREL_SIGNING_KEYS` is `{"keys": [{"kid": "...", "status": "active", "jwk": {...}}, ...]}`: exactly one `active` key signs, any number of `verify_only` keys verify and are published at `/.well-known/jwks.json`. Rotation: `references/operations.md`.
- **Client registration** (`auth.client.clients[]`, or files under `clients_files`): each client has an `id`, optional `labels` (which tenancy and quota rules read), `enabled`, and `methods`:
  - **`federation: [name]`**: recommended on Kubernetes. The Client presents a projected service-account JWT (`audience: ostrel`); a `federation` entry on the issuer names the trusted external issuer, `audience`, optional `condition` (CEL bool over `claims`) and `client_id` (CEL string over `claims`, e.g. `claims.sub`). The resulting id must exist in the registry, list that entry and be enabled. CI OIDC (GitHub Actions, issuer `https://token.actions.githubusercontent.com`) works the same way for workloads; for pushing contracts, use a **control** issuer (below).
  - **`client_secret: { hash }`**: argon2id PHC hash from `ostrel secret hash`; inline, or `hash_env` / `hash_file`. Recommended for dev and legacy only.
  - **`private_key_jwt: { jwks }` or `{ jwks_uri }`** (exactly one): the Client signs its own assertion with a registered public key.
- **Control plane roles**: `auth.control.issuers[]` trust the issuers of people's sign-in and of CI OIDC; `auth.control.roles.{viewer,operator,admin}` are CEL expressions over the token's `control` attributes (admin includes operator includes viewer). `auth.control.ui` (UI sign-in) and `auth.control.cli` (device-grant login for `ostrel ctl login`) name an issuer and a client id. `registry.ownership[]` maps a package prefix to a CEL rule over `control` deciding who may push contracts, which is how CI (a GitHub OIDC issuer with `repository` as an attribute) is limited to its own packages: the longest matching prefix decides, a package with no matching prefix may be pushed only by an admin. An ownership rule alone authorizes contract check and push under its prefix, so a CI identity needs the ownership rule and no `roles` entry.
- **User auth** (`auth.user.issuers[]`): trust external OIDC issuers whose end-user JWTs a Caller forwards on behalf of a user; CEL `attributes` mappings produce `user.subject`, `user.tenant`, `user.scopes`.
- Changes to the client registry need a restart (no hot reload).

Details and every key: `references/configuration.md` (auth section).

## Day-2

- **Upgrade**: run `ostrel migrate` as a Job first, then roll the nodes (`maxUnavailable: 0`). Run `ostrel config check` with the new binary against the live config before rolling (a new version may add required keys; the UI keys are an example). Procedure and pitfalls: `references/operations.md`.
- **Rotation**: signing keys and payload master keys are three rolling restarts each, never one. Steps in `references/operations.md`.
- **Observability**: tracing is off until `observability.otlp` names a collector (parent-based sampling, `sample_ratio` default 1.0); `/metrics` on the ops port serves Prometheus text (OpenMetrics with exemplars when `observability.metrics.exemplars` is on). Alert starting points (calls ending badly, slow calls, Backend errors, unserved queues, missing nodes, refused credentials) are in `references/operations.md`. Four gauges (`ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations`, `ostrel_responder_free_credits`) are facts of the cluster that one node exposes at a time: never `sum by (node)` them.
- **`ostrel ctl`** operates a cluster through its control port: `--server` (or `OSTREL_CONTROL_URL`) plus `OSTREL_TOKEN` or `ostrel ctl login`. `--output json|yaml` for scripts. Exit 1 on failure, **exit 3 when it cannot tell whether a write was applied: read the state before repeating**. Roles: viewer reads, operator cancels calls and removes registrations, admin also reads the audit log and the effective config and deletes unused contracts. The same Admin API is the web UI at `/ui/` and the MCP endpoint at `/mcp` on the control port.
- **Backend failover**: replication is asynchronous unless you make it synchronous; a call whose writes were not replicated is gone. For Redis, AOF and `min-replicas-to-write` narrow the window; for Postgres, `synchronous_commit` with `synchronous_standby_names`. Behaviour by case: `references/operations.md`.
- **Rolling restarts and Responders**: a Responder's move to another node is not instant; an op with no `wait_for_responder` waits only `housekeeping.claim_grace` (5 s) and then ends `OVERLOADED` (`executed: NO`, safe to repeat). Declare `wait_for_responder` (or retries including `OVERLOADED`) on ops that must ride through a rollout, or run at least two Responders per group.

## Which reference to read

- `references/configuration.md`: writing or reviewing any `ostrel.yaml`; what a key means, its default, and the full annotated example. Read before inventing a key.
- `references/deployment.md`: designing the deployment on any platform; the invariants with reasons, the eight example manifests one by one, probes and drain, port/exposure matrix, TLS rotation, Redis/Valkey and Postgres requirements and managed-service guidance, sizing, ECS/VM mappings.
- `references/operations.md`: upgrades, key rotation, the `ostrel` CLI surface, `ostrel ctl`, troubleshooting by outcome code, alerting, audit log, Redis and Postgres failover, the UI and MCP.

For contracts, SDKs and code generation, use the companion skill `ostrel-clients`. For the full normative text of any key, fetch `docs/spec/07-configuration.md` from github.com/naharoo/ostrel at the tag matching the deployed version.
