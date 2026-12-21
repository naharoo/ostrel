# Ostrel — User guide

How to use Ostrel: deploy it, connect to it, write contracts, and call and serve operations. The guide describes the complete product; the roadmap in [spec §31](../spec/31-milestones.md) is delivered ([archive of the plans](../milestones/README.md)) and [`DEFERRED.md`](../DEFERRED.md) lists what was left out on purpose. For the normative word on any behaviour, follow the links into the [specification](../spec/README.md).

| Page | What it covers |
|---|---|
| [Features](features.md) | The feature set, at a glance. |
| [Deployment](deployment.md) | Deployment strategies: dev mode, a single node, a Kubernetes cluster on Redis. |
| [Operating a cluster](operations.md) | Redis, a failover, upgrades and rolling restarts, what to alert on, key rotation, the release and what a node costs. |
| [The web UI, its login and MCP](ui.md) | The pages of the UI, turning it on, signing in, `ostrel ctl login` and the MCP tools. |
| [Connecting](connecting.md) | How Callers and Responders reach Ostrel: edges, authentication, the HTTP API. |
| [Contracts, calling and serving](contracts.md) | Writing, checking and pushing a contract; code generation; the Caller and Responder sides in Rust. |

## Five-minute tour

Run a dev node — in-memory Backend, permissive auth, every listener on localhost, no login, with the [web UI](ui.md) at `http://localhost:7790/ui/`:

```sh
ostrel dev
```

Push a contract and call an op over plain HTTP:

```sh
ostrel contract push orders.proto
curl -X POST http://localhost:7710/v1/ops/acme.orders.v1.Orders/Create \
  -H 'Content-Type: application/json' \
  -d '{"orderId": "o-1", "tenantId": "t-1"}'
```

With no Responder registered the call waits for one (up to the op's `wait_for_responder`) and then ends `NO_RESPONDERS` — start one with the [Rust responder example](contracts.md#serving-operations-rust) and the same call completes. From here: [contracts, calling and serving](contracts.md) for your ops and the SDK, [Deployment](deployment.md) when it leaves the laptop.
