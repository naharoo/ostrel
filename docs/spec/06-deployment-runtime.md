# 6. Deployment & runtime

## 6.1 Kubernetes objects

Ostrel v1 consists of exactly these Kubernetes objects (no Helm chart is shipped; example manifests live in `deploy/examples/` [SD]):

| Object | Command | Notes |
|---|---|---|
| **Deployment** (+ HorizontalPodAutoscaler) | `ostrel serve` | Stateless nodes. All listeners, the control port and the ops port run in the same pod. |
| **Job** (run before each rollout) | `ostrel migrate` | Idempotent backend layout init/upgrade. |
| **ConfigMap** | — | Mounted at `/etc/ostrel/ostrel.yaml`. |
| **Secret(s)** | — | Mounted as env vars or files: signing keys, payload keys, Redis URL/password, control cookie key, UI OIDC client secret, client secrets (if env refs used). |
| **Service(s)** | — | One per exposure: internal data (gRPC), public data (HTTP; fronted by ingress), control (internal only), ops (cluster-internal, scraped by Prometheus). |

There are **no** StatefulSets, DaemonSets or CronJobs. Housekeeping runs inside every node ([§22](22-clustering-reapers.md)).

`ostrel config check` SHOULD run in CI before the ConfigMap is applied, and MAY additionally run as an initContainer.

Redis is not deployed by Ostrel.

## 6.2 Ports [SD]

| Port | Purpose | Auth |
|---|---|---|
| 7700 | default internal gRPC listener (also serves `/oauth2/token`, `/.well-known/*`) | Client auth |
| 7710 | default public HTTP+SSE listener | per listener config |
| 7790 | control port: Admin API, UI, MCP | Control auth |
| 9090 | ops port: `/livez`, `/readyz`, `/metrics`, `/prestop?seconds=N` [SD] (answers 200 after N seconds, 0 to 60, on the node's clock, ready or not: what a pod's `preStop` hook asks, [ADR 0650](../adr/0650-the-ops-port-answers-prestop-after-the-wait-it-is-asked-for-so-a-prestop-hook-waits-on-every-kubernetes-version.md)) | none (cluster-internal) |

Listener ports are fully configurable ([§7.4](07-configuration.md)); these are defaults used by `ostrel dev` and examples.

## 6.3 Probes

- `GET /livez` → 200 while the process event loop is responsive. Never depends on the backend.
- `GET /readyz` → 200 only when ALL hold: backend reachable (a `now()` call succeeded within the last 5 s [SD]; with several shards, the home shard answered within that time, and a down shard other than the home shard does not fail readiness, [§22.6](22-clustering-reapers.md)); contracts loaded at least once; signing keys loaded; config valid; node not draining. Otherwise 503 with a JSON body listing failing checks.
- `GET /metrics` → Prometheus/OpenMetrics text.

## 6.4 Startup sequence

1. Parse CLI, load config file, validate (same code as `config check`). Abort on error.
2. Load secrets from env/files (signing keys, payload keys, cookie key). Abort if required ones are missing.
3. Initialize telemetry.
4. Connect backend; verify layout version (written by `migrate`); abort if the layout is older than required (message: "run ostrel migrate") or newer than supported.
5. Register node (`node_heartbeat`), start node heartbeat loop.
6. Load all contracts (`contracts(since: 0)`), build descriptor pools, re-validate every op's policy against the current config ([§9.9](09-registry.md)).
7. Fetch JWKS of configured issuers (failures are logged; retried in background; they do not block readiness, but tokens from that issuer fail until fetched). A node fetches the keys of every control issuer and federation entry, the issuers whose keys a token check of the node reads, in a background task of its own for each, started before it binds a port and stopped when it drains [SD]. A failed fetch is retried after one second, then after twice the wait before it, never more than a minute, on the node's clock [SD]. A cache fetches once at a time: a token that needs a fetch while one is in flight waits for it instead of making its own, and a token whose key the cache holds does not wait for it [SD] ([ADR 0202](../adr/0202-the-keys-of-every-issuer-are-fetched-in-the-background-by-a-task-of-ostrel-auth.md)).
8. Start reapers, sweepers, notification subscriptions.
9. Start ops port, control port, data listeners.
10. Mark ready.

A node installs its `SIGTERM` and `SIGINT` handlers as the first thing its process does after the runtime is up [SD]. A signal that arrives before that (argument parsing, telemetry, the runtime) meets the default disposition of the process, which ends it with nothing taken [SD], except where the node is the first process of a PID namespace, as it is in a container of the release image: the kernel drops a signal that process has no handler for, so a `SIGTERM` in that window does nothing, and the container ends at the end of its termination grace period by `SIGKILL`, with nothing taken [SD]. The handlers are installed before the config is read and before the Backend is connected [SD]. A signal received once the handlers are installed and before the last stop check of the start, which comes immediately before the control port and the data listeners start to listen, is noticed at the next step of the start, which stops there: the node gives up what it took (its lease, step 5), logs that it was stopped while it started, and exits 0 [SD]. A signal that arrives after that last check is not noticed until the node is ready: the node finishes starting and then drains as a node that is ready does [SD]. A start that aborts gives its lease up too, best effort, and exits 1 [SD]. A start that is dropped by the program that embeds the node gives its lease up as well, and ends no process, since the program goes on [SD]. A node binds the control port and every data listener before any of them serves [SD], and logs each address it binds in step 9 (`this node bound a port`: `port`, `listener`, `address`), so a node configured on port 0 says which port it got [SD].

## 6.5 Graceful shutdown (drain)

On SIGTERM (or SIGINT):

1. Mark not-ready (`/readyz` → 503) immediately.
2. Stop accepting new connections on data listeners.
3. On every open gRPC connection send HTTP/2 GOAWAY; on every `Session` send a `GoAway{reason: DRAINING}` frame; on every open `Invoke`/`Attach` stream of a **request-response** call send a `Moved` frame [SD] telling the SDK to re-attach elsewhere, then close the stream (a `Moved` that arrives before `Accepted` is a break before acceptance, [§17.4](17-cancellation-detach-attach.md)); on SSE streams that follow a request-response call or a Broadcast send an `event: reconnect` event with the call id, then close (an SSE request-stream cannot be resumed, so it gets no `reconnect`: step 4 ends it with a `final` event) ([ADR 0346](../adr/0346-a-draining-node-ends-an-sse-request-stream-with-an-interrupted-final-and-an-event-stream-with-reconnect.md)). A synchronous HTTP request waiting for its call is answered `202 Accepted` with `Location`, and a long-poll `GET` with the status it reads as the drain ends its wait, at once and without cancelling anything [SD] ([ADR 0345](../adr/0345-a-request-or-wait-that-the-node-drains-is-answered-at-once-and-cancels-nothing.md), [ADR 0352](../adr/0352-a-long-poll-that-the-drain-ends-reads-the-call-once-more.md)); a request that arrives on a kept-alive HTTP/1.1 connection after the stop reaches no handler, because the transport closes the connection after the answer in flight [SD] ([ADR 0347](../adr/0347-a-request-that-follows-another-on-a-kept-alive-connection-when-the-node-drains-reaches-no-handler.md)).
4. Streaming calls (`REQUEST_STREAM`, `STREAM_REQUEST`, `CHANNEL`) on this node are terminated with `STREAM_INTERRUPTED` after `node.stream_drain_grace` [SD default 5 s] so that in-flight items can flush.
5. Wait until all client connections are closed or `node.drain_timeout` [SD default 30 s] elapses.
6. Stop reapers, deregister node (best-effort), exit 0.

A node waits `node.ready_grace` [SD default 0] between steps 1 and 2: it is not ready from the first moment (`/readyz` answers 503), and its data listeners go on accepting connections for that long on the node's clock, so a Service or load balancer that withdraws the endpoint some moments after the readiness probe fails does not send connections to a node that refuses them. The housekeeping and the node's lease run through the grace, and `node.drain_timeout` begins when it ends, so the whole shutdown ends no later than `node.ready_grace` + `node.drain_timeout` + `node.shutdown_grace`. The order of the steps is unchanged, and the example manifests' `preStop` wait serves the same purpose from outside the process ([ADR 0640](../adr/0640-a-draining-node-accepts-for-its-ready-grace-between-marking-itself-not-ready-and-stopping-to-accept.md)). Every connection of a data listener or the control port still open when `node.drain_timeout` runs out is cut. The drain then waits for the cut connections to close, gives the housekeeping's stop and the node's lease up, all within `node.shutdown_grace` [SD default 5 s] after `node.drain_timeout`; a lease the backend does not answer for by then is abandoned with a warning, and it expires by itself [SD]. The ops port, which stays up through the drain, is stopped last and its open connections are cut at the latest when that same end of the shutdown is reached [SD]. A connection that holds the shutdown is one whose client does not acknowledge the shutdown ping [SD]. A node that cut at least one connection logs a warning naming the bound that ran out and how many it cut (up to two warnings, one for the drain timeout and one for the shutdown grace) and still exits 0 [SD]. A request-response call in flight on a cut connection is not cancelled: its caller's stream breaks, the call lives in the backend, and the caller re-attaches [SD]. A streaming call on a cut connection is subject to [§16.7](16-streaming.md) (a caller stream closed without Cancel) and ends as that section says [SD].

`terminationGracePeriodSeconds` MUST be ≥ `drain_timeout` + 5 s; with `node.shutdown_grace` above its 5 s default it must cover `drain_timeout` + `node.shutdown_grace`, and with a `node.ready_grace` above zero it must cover that as well [SD]. In-flight unary calls are not affected by node shutdown: their state is in the backend, responders reconnect and deliver results to another node, and callers re-attach ([§17.4](17-cancellation-detach-attach.md)). A pod waits before it stops, by a `preStop` wait of 5 s in the example manifests (an `httpGet` of the ops port's `/prestop`, [ADR 0650](../adr/0650-the-ops-port-answers-prestop-after-the-wait-it-is-asked-for-so-a-prestop-hook-waits-on-every-kubernetes-version.md)), so that the Service withdraws it before the node stops accepting connections, and the grace period covers that wait as well; the wait spares callers a reconnect to a node that is about to stop and is not what keeps their calls, which the SDK's re-attach does [SD] ([ADR 0536](../adr/0536-the-node-pod-waits-before-it-stops-because-a-node-with-nothing-to-drain-stops-before-the-service-withdraws-it.md)).

## 6.6 Linkerd and network notes

- Linkerd balances HTTP/2 **per request (stream)**; each `Invoke` is its own stream and is balanced independently. A `Session` is pinned to one node for its lifetime; that is correct because invocations reach it through the backend.
- Linkerd and any ingress/load balancer MUST NOT impose request timeouts shorter than the largest op timeout (`caps.max_timeout`), and idle timeouts MUST exceed the keepalive intervals. Document in deploy examples: Linkerd `timeout` policies unset (or ≥ `caps.max_timeout`) for Ostrel routes.
- Keepalives: gRPC listeners send HTTP/2 PING every `keepalive.interval` [SD 20 s] and close if not acknowledged within `keepalive.timeout` [SD 10 s]; SSE sends a comment line `: ka` every `listeners[].http.sse_keepalive_interval` [SD 15 s]; SDKs send HTTP/2 PINGs at the same rate.
- HTTP/2 PINGs are hop-by-hop: behind Linkerd they only reach the local proxy and cannot detect a dead node end-to-end. Therefore Ostrel also sends an **application-level `Keepalive` frame** on every open `Invoke`/`Attach` stream every `housekeeping.invoke_keepalive_interval` [SD 30 s], which `Accepted.keepalive_interval` tells the caller. If an SDK misses 3 consecutive keepalives it treats the stream as broken: request-response calls re-attach ([§17.4](17-cancellation-detach-attach.md)), streams report `STREAM_INTERRUPTED`. Session liveness is covered by `HeartbeatAck`s (an SDK that gets no `HeartbeatAck` for 3 heartbeat intervals reconnects and resumes).
