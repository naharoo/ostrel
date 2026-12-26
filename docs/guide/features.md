# Features

What Ostrel does, grouped by concern. Every item links to the section of the [specification](../spec/README.md) that defines it.

## Location-transparent RPC

- Callers invoke operations by name (`acme.orders.v1.Orders/Create`), never by host. Responders register to serve operations in named **groups**; Ostrel load-balances within a group. ([§11](../spec/11-call-lifecycle.md))
- Four exchange patterns, derived from the protobuf `stream` keywords: request-response, request-stream, stream-request, channel. ([§8.2](../spec/08-contracts-idl.md), [§16](../spec/16-streaming.md))
- **Broadcast**: one call delivered to one Responder in every group, with a Collect Policy (`ALL`, `FIRST_OK`, `QUORUM(n)`) deciding when the call is done. ([§15](../spec/15-broadcast.md))
- Group selection per op: `ANY`, `PREFERRED` (ordered fallback), or `TARGETED` (a CEL expression or the caller picks the group). ([§11.4](../spec/11-call-lifecycle.md))

## Contracts first

- Every operation is declared in plain protobuf; policy lives in the contract as `ostrel.op` options. ([§8](../spec/08-contracts-idl.md))
- A built-in **Registry** stores contracts as immutable revisions, validates every push (naming, options, semantic rules, CEL, servability) and refuses breaking changes within a major version, each violation reported with a stable rule code. ([§9](../spec/09-registry.md))
- Every payload is schema-validated against the call's revision, including the enforced subset of protovalidate rules. ([§9](../spec/09-registry.md))
- Declared application errors are part of the contract and arrive typed at the Caller. ([§12.4](../spec/12-outcomes.md))

## Long-running calls, done correctly

- Timeouts from seconds to hours; a call survives node restarts and redeploys because its state lives in the Backend, not on a node. ([§11](../spec/11-call-lifecycle.md))
- Callers can `start()` a call, detach, and **attach** again later — from another process, through a broken connection, or by idempotency key. ([§17](../spec/17-cancellation-detach-attach.md))
- Responders report **progress**; attached Callers receive it live. ([§18.7](../spec/18-responders.md))
- Cancellation propagates to the running Handler, with acknowledged stop semantics. ([§17](../spec/17-cancellation-detach-attach.md))

## Delivery guarantees

- `AT_MOST_ONCE` or `AT_LEAST_ONCE` per op; lease-based **redelivery** when a Responder dies mid-attempt. ([§11.6](../spec/11-call-lifecycle.md), [§13.6](../spec/13-retries-redelivery.md))
- Policy-driven **retries** with backoff, jitter, retryable-outcome selection and retry headroom before the deadline — enforced by Ostrel, never improvised by SDKs. ([§13](../spec/13-retries-redelivery.md))
- **Idempotency and deduplication**: a key from a request field or a header, a dedup window and a CEL-computed scope; a duplicate joins the original call and gets its stored result. ([§14](../spec/14-idempotency-dedup.md))

## Streaming

- Server-, client- and bidirectional streams with credit-based flow control in both directions, bounded by `window_items`/`window_bytes`, per-item validation and idle timeouts. ([§16](../spec/16-streaming.md))

## Security

- Workload auth: Ostrel is an OAuth 2.0 authorization server for its clients (client credentials grant), with secrets, private-key JWT, or **federation** — e.g. Kubernetes service-account tokens, so a pod authenticates with no secret at all. ([§25](../spec/25-auth.md))
- End-user auth: Ostrel is a resource server for external OIDC issuers; calls can be made on behalf of a user, with identity attributes extracted by CEL mappings. ([§25](../spec/25-auth.md))
- Per-op, CEL-based **authorization** over client, user, tenant and request fields; deny by default. ([§25.7](../spec/25-auth.md))
- Optional payload **encryption at rest** (AWS KMS or static key), short-lived tokens, no secrets in config files. ([§27](../spec/27-payload-encryption.md))

## Quotas and capacity

- Rate (GCRA) and concurrency quotas keyed by a CEL expression (per tenant, per client, …), exact or node-local; per-group in-flight bounds; Responder-declared capacity with credit-based claiming. ([§26](../spec/26-quotas-capacity.md))

## Deployment

- One stateless binary, horizontally scalable; all shared state in a pluggable **Backend** (in-memory, Redis or Postgres). ([§6](../spec/06-deployment-runtime.md), [§19](../spec/19-backend-abstraction.md))
- Kubernetes-native: Deployment + HPA, a `migrate` Job, probes, graceful drain that moves clients elsewhere without failing in-flight unary calls. ([§6](../spec/06-deployment-runtime.md))
- Two edges: a gRPC listener for SDKs and an HTTP+SSE listener for browsers and external clients — plain `POST`, long-poll, async calls and server-sent events, with JSON transcoding. ([§23](../spec/23-edge-grpc.md), [§24](../spec/24-edge-http.md))
- `ostrel dev` for a zero-config local node. ([§5](../spec/05-binary-subcommands.md))

## Observability and operations

- OpenTelemetry traces, structured logs with call context, Prometheus metrics, audit log. ([§28](../spec/28-observability.md))
- Control plane: Admin API, built-in UI, `ostrel ctl` CLI and an MCP endpoint, with role-based control auth. ([§29](../spec/29-control-plane.md))

## SDKs

- First-class SDKs for Rust, Java, TypeScript (Node.js) and Python, sharing one version line with the binary; typed stubs from `protoc-gen-ostrel` over each language's standard protobuf types. ([§30](../spec/30-sdks-codegen.md))
- SDKs reconnect, resume Sessions and re-attach to calls transparently; capability negotiation keeps older SDKs working. ([§30.4](../spec/30-sdks-codegen.md))
- Test kits: an in-process node for Rust (`ostrel-testkit`), container-based kits elsewhere — Testcontainers in Java and Python, the `docker` command line in TypeScript. ([§30.10](../spec/30-sdks-codegen.md))

## Non-goals (v1)

Ostrel is an RPC system, not a message bus: no topics or publish–subscribe, no exactly-once execution, no stream resumption or stream Broadcast, no gRPC-Web (browsers use the HTTP edge). The full list is in [§1.3](../spec/01-product-overview.md).
