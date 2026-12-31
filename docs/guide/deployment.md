# Deployment

Ostrel is one stateless binary. Every node of a cluster is identical: it runs the data listeners, the control port, the ops port and the housekeeping tasks, and keeps all shared state in the **Backend**. That gives three deployment strategies, from a laptop to a highly available cluster. Normative details: [§5](../spec/05-binary-subcommands.md) (binary), [§6](../spec/06-deployment-runtime.md) (deployment & runtime), [§7](../spec/07-configuration.md) (configuration).

## 1. Dev mode — a laptop

```sh
ostrel dev
```

One process, the in-memory Backend, permissive auth (any `client_id` gets a token, no credentials needed), all listeners on localhost defaults, the UI without login, and a banner that says all of that loudly. Dev mode is reachable only through this subcommand, never through config — a production config cannot accidentally become a dev node.

Default ports (configurable in `serve`, fixed in `dev`):

| Port | Purpose |
|---|---|
| 7700 | internal gRPC listener (SDKs; also serves `/oauth2/token` and `/.well-known/*`) |
| 7710 | public HTTP+SSE listener |
| 7790 | control port: Admin API, UI, MCP |
| 9090 | ops port: `/livez`, `/readyz`, `/metrics` |

For tests, prefer the embedded equivalent: `ostrel-testkit` starts the same node in-process with ports the OS picks and a clock the test holds ([§30.10](../spec/30-sdks-codegen.md)).

## 2. A single node — in-memory Backend

```sh
ostrel serve --config /etc/ostrel/ostrel.yaml   # backend.kind: memory
```

Real config, real auth, no external dependencies — suitable for a staging box or an appliance-style install where losing in-flight state on restart is acceptable. **Exactly one replica**: the in-memory Backend is private to the process, so a second replica would be a second, unrelated cluster. The node logs a warning saying so at startup and every ten minutes ([§5.3](../spec/05-binary-subcommands.md)).

## 3. A cluster on any platform — the invariants

The production shape is N stateless nodes sharing a Redis Backend. What follows holds on Kubernetes, ECS, VMs and bare metal alike; each statement is stated once here, with its reason, and the next section shows them as Kubernetes objects.

- **Stateless nodes.** All shared state — call state, queues, leases, stream items — lives in the Backend, and every node runs the reapers that recover work from a dead peer ([§22](../spec/22-clustering-reapers.md)). So any node can be killed at any time without losing a unary call, and capacity is added by adding identical replicas. The correctness of call state does not depend on a node's clock: the Backend's time rules. Token checks (`exp`, `nbf`, `iat`, 30 s of leeway by default) and the timing of a signing-key rotation do run on the node's clock, so keep every node's time synchronised as on any host.
- **One binary.** Run the static musl binary (`ostrel-x86_64-unknown-linux-musl`, `ostrel-aarch64-unknown-linux-musl`, with `SHA256SUMS`) or the distroless image `ghcr.io/naharoo/ostrel:X.Y.Z` (linux/amd64 and linux/arm64, user 65532, entrypoint `/usr/local/bin/ostrel`, no shell). Pin the version: there is no `latest` tag ([what a release contains](operations.md#what-a-release-contains)).
- **Migrate before every rollout, once.** `ostrel migrate --config <file>` initialises or upgrades the Backend's layout, is idempotent, and exits 0 on success ([§5](../spec/05-binary-subcommands.md)). Run it as one run to completion per new version, before any node of that version starts, never once per node: a node refuses to start on a layout older than it requires or newer than it supports. The Kubernetes Job is that one run (`deploy/examples/30-migrate-job.yaml`, awaited before `40-node.yaml` is applied); [Upgrading](operations.md#upgrading) has the sequence.
- **One config file, read once.** The YAML file is the only source of configuration besides the built-in defaults (the global flags `--log-format` and `--log-level` set logging), read once at startup; every change is a rolling restart ([§7.1](../spec/07-configuration.md)). Secrets never appear in it: a secret field `foo` is given as `foo_env` (the name of an environment variable) or `foo_file` (a path), exactly one of them. Run `ostrel config check --config <file>` before applying any config; `--with-backend` also reaches the Backend, and `--no-secrets` skips resolving the references.
- **Listeners.** The ports are configurable in `serve`; their roles are not:

  | Port | Role | Expose |
  |---|---|---|
  | 7700 | gRPC data (SDKs; also `/oauth2/token` and `/.well-known/*`) | to Callers and Responders |
  | 7710 | HTTP+SSE data | to HTTP Callers, typically behind an ingress or load balancer |
  | 7790 | control: Admin API, UI, MCP | internal only (operators) |
  | 9090 | ops: `/livez`, `/readyz`, `/metrics`, `/prestop` | internal only (probes, scraping) |

- **Probes.** Point the platform's liveness check at `/livez` and its readiness (load-balancer health) check at `/readyz`, both on the ops port. `/readyz` is 200 only when the Backend answers, contracts are loaded, keys are present and the node is not draining; `/livez` never depends on the Backend, so a Backend outage does not make the platform kill every node ([§6.3](../spec/06-deployment-runtime.md)).
- **Graceful drain.** On SIGTERM a node turns `/readyz` to 503 and moves its connections, Sessions and Callers elsewhere; unary calls are unaffected, streaming calls on the node end with `STREAM_INTERRUPTED` ([rollouts and graceful drain](#rollouts-and-graceful-drain)). The platform must therefore grant a termination grace of at least `node.drain_timeout` (30 s by default) plus 5 s; add `node.shutdown_grace` where it is above 5 s, `node.ready_grace` where it is above zero, and any preStop wait. A node should be out of the load balancer before it stops accepting connections: where the platform has no preStop hook (ECS, systemd), set `node.ready_grace`, the in-process wait between going not ready and stopping to accept; on Kubernetes the example waits with `/prestop?seconds=5` on the ops port (0 to 60 s), because the image has no shell and the native `sleep` action needs Kubernetes 1.30.
- **TLS from disk.** A listener with `tls: { cert_file, key_file }` terminates TLS itself and rereads both files every 5 seconds, so certificate rotation is replacing the two files together (a symlink swap does): no restart, open connections untouched. Omit `tls` on a data listener where a mesh or load balancer terminates it. `tls` is a key of the data listeners only: the control and ops ports are plaintext, so keep them network-internal or put a TLS-terminating proxy in front of the control port.
- **Backend requirements.** Redis OSS 7.0+ or Valkey 7.2+, standalone or Sentinel-managed; Redis Cluster is not supported. `maxmemory-policy` must be `noeviction` (a node refuses to start on any other where it can read the policy). Persistence is the operator's choice: AOF with `appendfsync everysec` is recommended. A managed Redis or Valkey (ElastiCache, Memorystore and the like) is fine when it meets these; where the node's user may not run `CONFIG`, the node cannot check the policy, so set it yourself. The node's Redis user needs the recommended ACL, including `&PREFIX*` for publish and subscribe on Redis 7; a restricted managed-Redis user without it fails on scripts and pub/sub. Details: [Redis](operations.md#redis).
- **Size for load, keep a floor.** The example HPA scales on CPU (target 70 %, 3 to 10 replicas) and its PodDisruptionBudget lets one node be unavailable at a time; the rollout strategy keeps old nodes serving while new ones start (`maxUnavailable: 0`). These are the example's defaults, not a rule of the project: elsewhere, scale on load, keep a floor of nodes and take few down at a time, whether for maintenance or a rollout. A node needs at least two CPUs ([rolling restarts](operations.md#rolling-restarts)).
- **Proxies in the path** must not impose a request timeout shorter than `caps.max_timeout`, and idle timeouts must exceed the keepalive intervals ([service mesh and load balancers](#service-mesh-and-load-balancers)).

To deploy somewhere else, map each invariant to the platform's primitive: a one-off migrate step per version, run to completion before any node of that version starts (an ECS one-off task, a one-shot systemd unit run once per deploy, or a step of the deploy pipeline, as the Kubernetes Job is), never a pre-start step of the node's own unit; liveness (replacement) on `/livez` and readiness (routing) on `/readyz`, kept apart where the platform lets you (a load-balancer target-group check on `/readyz` also cycles tasks where it is the only health check, so a Backend outage can replace every task: set generous unhealthy thresholds); a stop timeout covering the drain and `node.ready_grace`. The project tests Kubernetes only; any other mapping is derived from these invariants and is the operator's to verify.

## 4. A cluster on Kubernetes — the worked example

The invariants above, as Kubernetes objects. Nodes scale horizontally; calls survive any single node's death because call state, queues, leases and stream items live in the Backend.

Ostrel v1 is exactly these Kubernetes objects — no StatefulSets, DaemonSets or CronJobs, and no Helm chart; example manifests live in `deploy/examples/`:

| Object | Role |
|---|---|
| Deployment (+ HPA) | `ostrel serve` — the stateless nodes; the Deployment names no `replicas`, the autoscaler owns the count (and needs the metrics API: without one it never raises it, and you scale by hand) |
| Job, before each rollout | `ostrel migrate` — idempotent Backend layout init/upgrade |
| ConfigMap | mounted at `/etc/ostrel/ostrel.yaml` |
| Secret(s) | signing keys, Redis URL, cookie key, UI OIDC secret — env vars or files, never in the ConfigMap |
| Services | one per exposure: internal gRPC, public HTTP (behind ingress), control (internal), ops (scraped by Prometheus) |

Redis itself is not deployed by Ostrel; bring your own (managed or operator-run).

### Replacing what the examples publish

`deploy/examples/` is for trying Ostrel, and its `20-configmap.yaml` carries three things that are published: the secret
`example-secret` of both clients (the hash is in the file, the secret in this guide and the script that tests it), the
role `example-admin` holds on the control port (it can push contracts, cancel calls and read the audit log), and an
`authz` that lets every client call and serve every op. The example Redis is marked the same way. Before real use:

1. Give each client a secret of its own: `ostrel secret hash` reads the secret on standard input and prints the hash to
   put under `auth.client.clients[].methods.client_secret.hash`. Keep the secret in whatever hands it to the client, never
   in the ConfigMap.
2. Name your operators in `auth.client.control.roles` (the role expression of `admin`, which in the example matches the
   subject `example-admin`), or drop the `example-admin` client and use your own issuer for the control port.
3. Replace `auth.authz.default_call` and `default_serve` with rules that name who may call and serve what, or set them to
   `"false"` and grant per op.
4. Remove the `ostrel.io/example-only` annotation from the ConfigMap and the Redis once nothing in them is an example.

### Minimal cluster config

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
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
    require_client_auth: true
    serve_oauth: true
  - name: public
    kind: http
    bind: 0.0.0.0:7710
    expose: [public]
    require_client_auth: false
    accept_user_auth: true

control:
  bind: 0.0.0.0:7790

auth:
  client:
    issuer: https://ostrel.internal.acme.com
    audience: ostrel-prod
    signing_keys_env: OSTREL_SIGNING_KEYS
    federation:
      - name: k8s
        issuer: https://oidc.eks.eu-west-1.amazonaws.com/id/EXAMPLE
        audience: ostrel
        client_id: "claims.sub"
  authz:
    default_call: "false"
    default_serve: "false"

observability:
  otlp: { endpoint: http://otel-collector.observability:4317, protocol: grpc, sample_ratio: 0.1 }
```

The full annotated example — quotas, tenancy, user and control auth, registry ownership, payload encryption — is [Appendix B](../spec/b-example-config.md). Validate it in CI before applying the ConfigMap:

```sh
ostrel config check --config ostrel.yaml
```

### Deployment essentials

```yaml
containers:
  - name: ostrel
    args: ["serve", "--config", "/etc/ostrel/ostrel.yaml"]
    ports:
      - { containerPort: 7700 }   # gRPC data
      - { containerPort: 7710 }   # HTTP data
      - { containerPort: 7790 }   # control
      - { containerPort: 9090 }   # ops
    readinessProbe: { httpGet: { path: /readyz, port: 9090 } }
    livenessProbe: { httpGet: { path: /livez, port: 9090 } }
    envFrom:
      - secretRef: { name: ostrel-secrets }   # OSTREL_SIGNING_KEYS, OSTREL_REDIS_URL, OSTREL_COOKIE_KEY, …
```

- Run the migrate Job (`args: ["migrate", "--config", …]`) before each rollout; a node refuses to start on a layout older than it requires.
- `/readyz` is 200 only when the Backend answers, contracts are loaded, keys are present and the node is not draining; `/livez` never depends on the Backend ([§6.3](../spec/06-deployment-runtime.md)).
- `terminationGracePeriodSeconds` must be at least `node.drain_timeout` + 5 s (`node.shutdown_grace` where above 5 s, `node.ready_grace` where above zero), and the `preStop` wait beyond that. The example manifests in `deploy/examples/` wait 5 s in `preStop` by an `httpGet` of the ops port's `/prestop?seconds=5`, which answers after that wait (the image has no shell, and the native `sleep` action needs Kubernetes 1.30, so the route is what works on every version; `/prestop` takes 0 to 60 seconds) so that the Service withdraws a pod before its node stops accepting connections, and set 45 s: the wait, the 30 s drain and the 5 s shutdown grace, with room. The wait spares callers a reconnect to a node that is about to stop; it is not what keeps their calls: without it a node with nothing to drain stops within milliseconds, a caller that connects in the moment before the Service withdraws it waits 10 s for the connection, and the SDK attaches to the call again on a new connection.
- A listener with `tls: { cert_file, key_file }` terminates TLS itself, on a gRPC or an HTTP port alike; omit it where the mesh or ingress terminates TLS. The node reads both files again every 5 seconds, so a renewed certificate (a rotated Kubernetes secret, for one) is served to new connections without a restart and open connections are untouched. Replace the two files together, as a symlink swap does: a pair that does not match, or a file that cannot be read, is warned about once and the certificate in use stays.

### Rollouts and graceful drain

On SIGTERM a node immediately turns `/readyz` to 503, stops accepting connections, and moves everyone elsewhere: gRPC connections get GOAWAY, Responder Sessions get `GoAway{DRAINING}` and resume on another node keeping their in-flight work, Callers on request-response calls get a `Moved` frame and re-attach transparently, SSE consumers following a request-response call or a Broadcast get a `reconnect` event, and a synchronous HTTP request still waiting is answered `202` with its `Location`, so no async call is lost. **In-flight unary calls are not affected by a rolling restart**: their state is in the Backend; only streaming calls on the draining node end, with `STREAM_INTERRUPTED`, after a short flush grace ([§6.5](../spec/06-deployment-runtime.md)).

**A Responder's move to another node is not instant**, and a call admitted while it is away is not delivered until it is back. The registrations stay leased, so the node queues the call; an op that declares no `wait_for_responder` waits only `housekeeping.claim_grace` (5 s by default) for a Responder to claim it, and then the call ends `OVERLOADED` with `executed: NO`, which is safe to repeat. A Responder opens its session again at once after a `GoAway`; an attempt that no node answers is given up after 2 s, then 4 s, 8 s and 10 s, and a cluster behind a NodePort or a load balancer can leave an attempt unanswered for a moment while its endpoints change. To ride through a rolling restart, declare `wait_for_responder` on the ops (longer than the longest such gap; the `kind` acceptance uses 30 s with a 60 s timeout), or declare `retry.max_attempts` above one with `OVERLOADED` in `retry_on`, or run at least two Responders per group, which only helps while their sessions are on different nodes.

### Service mesh and load balancers

- Linkerd balances HTTP/2 per stream, which is exactly right: each call is its own stream, while a Responder's Session stays pinned to one node by design.
- No proxy or ingress on the path may impose a request timeout shorter than the largest op timeout (`caps.max_timeout`) — Ostrel calls legitimately run for hours. Idle timeouts must exceed the keepalive intervals.
- Ostrel sends application-level keepalives on every open call stream, so SDKs detect a dead node end-to-end even behind a mesh ([§6.6](../spec/06-deployment-runtime.md)).

## Turning tracing on

A node exports spans only when `observability.otlp` names a collector; without it the node has no exporter, starts no trace and reads no record to describe a call.

```yaml
observability:
  otlp:
    endpoint: http://otel-collector.observability:4317   # for protocol: http, a base URL: /v1/traces is appended
    protocol: grpc                                       # or http
    headers_env: OTEL_COLLECTOR_HEADERS                  # name=value pairs, comma separated; a secret, never printed
    sample_ratio: 0.1                                    # of the traces the node starts; default 1.0
  trace_user_attributes: [subject]                       # optional, opt-in: may be personal data
```

- **Sampling is parent-based.** A call whose caller sent a trace context follows the caller's sampled flag: sampled, it exports; not sampled, nothing exports from any node or SDK. A call whose caller sent none starts a trace at admission, sampled when its id falls under `sample_ratio`. A caller that sets the sampled flag costs the node a bounded queue, never an unbounded one.
- **Which spans you see**, all in one trace: `ostrel.call {op}` (CLIENT) from the caller's SDK; `ostrel.admit {op}` (SERVER) from the node that received the call, once per admission, so an attached duplicate or a re-attach has its own, linked to the call span; `ostrel.call {op}` (INTERNAL) and `ostrel.attempt {op}` (PRODUCER) from whichever node ended the call or the attempt, emitted when they end with the Backend's times, so a retry is a sibling attempt and a call that lived for hours on three nodes is still one trace; `ostrel.handle {op}` (CONSUMER) from the Responder's SDK, a child of the attempt span. The call span carries the events `cancel_requested`, `deadline_reached`, `retry_scheduled` and `redelivered`.
- **Attributes** are the system, the op, the call id, the attempt and group, the exchange pattern, the outcome and whether the handler executed, the Client id, the tenant (unless `logs.include_tenant` is off) and, for each name in `trace_user_attributes`, `ostrel.user.<name>`. A payload or a token is never an attribute. The attributes of a user are kept in the call's record in the clear for a sampled call, until payload encryption covers them.
- **Spans go through a bounded queue** that drops and counts what does not fit; an export is given up after 10 seconds, and a drain flushes for at most 5 seconds.
- **Log lines of a call** carry `trace_id` and `span_id`: the attempt's span where the line is of an attempt, else the call's.

### Logging payloads

An op with `log_payloads: true` (in the contract, the service defaults, or the cluster's `defaults.op_policy`) has its request payload logged once at admission and its response, or declared error, once where the result is recorded, as JSON cut to 4 KiB, **only when the node's log level is DEBUG**. **This writes what callers and Responders exchange into your logs**, after decryption, so treat the log store with the care of the data itself; turn it on for one op while you look into it, not for a cluster. **DEBUG is global**: the node has one log level, so `--log-level debug` writes the payloads of every op that opted in, and an operator who turns DEBUG on for any other reason gets them too. A payload larger than 64 KiB on the wire, or one that does not decode, is logged as its size; a payload cut at 4 KiB says how large it was on the wire. The first item of each direction of a stream is logged as well, the one the caller sends and the one the Responder sends, from the plaintext before it is sealed; later items are not logged, and a Responder's first item is logged again by an attempt that is delivered again. A result the Backend refused, or saw before, writes no line. Tokens are never logged.

## Metrics an operator alerts on

Every node serves Prometheus text on `/metrics` of the ops port; a scrape that asks for `application/openmetrics-text`
gets the OpenMetrics exposition, which carries the trace id of a sampled call as the exemplar of its duration when
`observability.metrics.exemplars` is on. Worth an alert:

- `ostrel_calls_total` by `outcome`, and `ostrel_call_duration_seconds` by `op`: the rate of calls that do not end `OK`
  and their latency.
- `ostrel_queue_depth` and `ostrel_responder_free_credits` by `op` and `group`: calls waiting while a group has no
  free credit; `ostrel_queue_depth` with group `*` is the calls nobody serves.
- `ostrel_registrations` by `op` and `group`: an op whose series is gone has no registration (the series goes, it does
  not fall to 0; alert with `absent`, as [Operations](operations.md#what-to-alert-on) does). `ostrel_calls_in_flight` by `op`.
- `ostrel_auth_failures_total` by `surface` and `reason`: a burst of refused credentials.
- `ostrel_backend_errors_total` and `ostrel_backend_requests_seconds` by `method`: the Backend failing or slow.
- `ostrel_connections` by `listener` and `ostrel_sessions`: the load a node carries.

`ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations` and `ostrel_responder_free_credits` are facts of
the cluster, not of a node. One node at a time reads them from the Backend and exposes them, every other node exposes
none, and they carry no `node` label, so a dashboard must not sum them by node and must not expect them from every
node: query them as they are, without a `sum by (node)`. When the node that exposes them stops, another takes over
within about twenty seconds of its last reading.

## Choosing a Backend

| | `memory` | `redis` | `postgres` |
|---|---|---|---|
| Replicas | exactly 1 | N, horizontally scaled | N, horizontally scaled |
| Survives node restart | no | yes | yes |
| Survives Backend restart | — | per your Redis durability (AOF/replica) | yes (a durable database) |
| Use for | dev, tests, single-box installs | production | production, where Postgres already runs or Redis durability is not enough |

All three adapters pass the same conformance suite, so semantics never differ — only durability and multi-node reach do ([§19](../spec/19-backend-abstraction.md)). A Postgres Backend wants one thing the Redis example does not show: a pooler must be PgBouncer 1.21 or later in transaction mode with `max_prepared_statements` above zero, and then needs notifications switched off or a direct listen URL; [the operations page](operations.md#postgres) says which. A minimal Postgres block, in place of the `redis:` one of the cluster config above:

```yaml
backend:
  kind: postgres
  postgres:
    url_env: OSTREL_POSTGRES_URL   # postgres://user:pass@host-1,host-2:5432/ostrel?target_session_attrs=read-write
    schema: ostrel
    tls: { enabled: true, ca_file: /etc/ostrel/postgres-ca.pem }
```

## Operating a cluster from the command line

`ostrel ctl` reads and operates a cluster through its control port. Name the control port with `--server` (or
`OSTREL_CONTROL_URL`) and give a token in `OSTREL_TOKEN`:

```sh
export OSTREL_CONTROL_URL=https://ostrel.example:7790
export OSTREL_TOKEN=…
ostrel ctl nodes list
ostrel ctl calls list --state running --op acme.orders.v1.Orders/Create
ostrel ctl --output json audit list --since 1h
ostrel ctl calls cancel c_… --reason "a stuck call"
```

`--output json` and `--output yaml` print the answer whole, which a script reads; the default table is for a
person. A command that fails prints why on the error stream and leaves with 1. It leaves with 3 when it
cannot tell whether a write was applied (the control plane answered that it may have been): read the state
before you repeat it. `ostrel contract check` and `ostrel contract push` take the same `--server`.

### Logging in

Where the cluster configures `auth.control.cli`, a person logs in instead of holding a token:

```sh
ostrel ctl --server https://ostrel.example:7790 login
ostrel ctl --server https://ostrel.example:7790 whoami
ostrel ctl --server https://ostrel.example:7790 logout
```

`login` first says which server the token is for and which provider is asked, so that you can stop if either is not the one you meant, then prints a verification URL and a code on the error stream: open the URL on any device, enter the code,
and the command finishes. It needs an identity provider that offers the device authorization grant; one that
does not is operated with `OSTREL_TOKEN`. The login is kept in `$XDG_CONFIG_HOME/ostrel/credentials.json`
(`~/.config/ostrel/credentials.json` without it), a file only you can read: `ostrel` refuses a file others can
read until you run `chmod 600` on it. One file holds the logins to every cluster you use. `OSTREL_TOKEN`, when
set, is used instead of the login, which is how a CI job runs. An expired login is refreshed on its own when
the provider gave a refresh token; otherwise run `login` again. `logout` revokes the refresh token at the provider's revocation endpoint and forgets the login on this machine whatever comes of it: the revocation is attempted first, and the login is forgotten after it however that went. When the revocation cannot be made (the Ostrel control plane or the provider cannot be reached or answers an error, the control plane names another issuer than the one that issued the login, the revocation endpoint is plain `http://` to another machine or redirects) the login is still forgotten and the command fails saying why, so logging out of a decommissioned or unreachable cluster exits non-zero. A login that holds no refresh token has nothing to revoke: it is forgotten, the command succeeds, and an access token still valid lives until it expires. When the provider names no revocation endpoint the command succeeds and says that the refresh token stays valid until it expires, which matters for a lost laptop. `auth.control.cli.scopes` (default `[openid]`) names the scopes the login asks for: write `offline_access`, or the scope that selects the audience, there when your provider needs it. The directory of the file is refused when others can enter it or another user owns it, and a relative `XDG_CONFIG_HOME` is ignored.

### Who may do what

A token is mapped to a role by `auth.control.roles`, each a CEL expression over the token's `control` identity.
A **viewer** reads: contracts, ops, registrations, calls, nodes, clients, listeners and `whoami`. An
**operator** also cancels: one call (`ostrel ctl calls cancel <call-id> --reason "…"`), or every call that
matches a filter (`calls cancel-bulk`, at most 1,000 cancels a request; it says when more remain, and `--all`
asks again until none do), and removes a registration (`registrations deregister <reg-id>`; the Responder may
register again at once). An **admin** also reads the audit log and the effective config, and deletes a contract
nothing uses. A command a role may not run leaves with 1 and says which role it needs and which the token has:

```text
Forbidden (403): the `operator` role is required and the bearer token grants `viewer`
```

A cancel an operator makes ends the call `CANCELLED` for its caller and tells the Responder to stop. It is
recorded with the operator's subject and the reason; a cancel of a call that already ended changes nothing and
says `made: false`.

### The audit log

Every write of the Admin API is recorded whether it was allowed or refused, and so are the contracts pushed,
the nodes started and the requests the control port refused. Read it as an admin:

```sh
ostrel ctl --output json audit list --since 1h
```

A record names what happened (`action`, such as `call.cancelled` or `control.denied`), who did it (`actor`: the
surface, the subject and the address), what it concerned (`target`), the `details`, and the `outcome`:
`accepted`, `denied`, or `unconfirmed`. The newest is first. Records are kept for `audit.retention` (7 days by
default) and then removed by a sweep; a record is never edited.

### An unconfirmed write

When the control plane cannot tell whether a write reached the Backend (the Backend failed in the middle of
it), it answers 503, `ostrel ctl` leaves with 3, and the audit log says `unconfirmed`. The write may have been
applied: read the call, the registration or the contract before you repeat it. A repeat of a cancel is safe
(`made: false`); a bulk cancel that is repeated cancels only what is still running.
