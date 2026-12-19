# Connecting to Ostrel

Clients reach Ostrel through one of two edges, and authenticate as workloads, as end users, or both. Normative details: [§23](../spec/23-edge-grpc.md) (gRPC edge), [§24](../spec/24-edge-http.md) (HTTP edge), [§25](../spec/25-auth.md) (auth), [§30](../spec/30-sdks-codegen.md) (SDKs).

## The two edges

| Edge | For | Supports |
|---|---|---|
| **gRPC listener** | SDKs (Rust, Java, TypeScript, Python) — Callers and Responders | everything: all four exchange patterns, Sessions, attach, Broadcast, progress |
| **HTTP+SSE listener** | browsers, curl, anything that speaks HTTP | request-response (sync, async, long-poll), Broadcast as one document or as server-sent events, and request-stream over server-sent events; an op whose caller sends items (stream-request, channel) is refused `400` with detail code `PATTERN_UNSUPPORTED` |

Which ops a listener serves is decided by visibility labels: an op's `expose: ["internal", "public"]` meets the listener's `expose:` list. An internal-only op simply does not exist on the public listener.

## Workload authentication

Ostrel is its clients' OAuth 2.0 authorization server: a client presents its credentials at the token endpoint (`POST /oauth2/token`, served on every listener with `serve_oauth` — on by default for gRPC listeners, optional on HTTP ones — and on the control port) and gets a short-lived access token that every data-plane request carries. SDKs do all of this automatically, including refresh at two-thirds of the token's lifetime.

Three credential methods:

- **Federation** (recommended on Kubernetes): the client presents a JWT from a trusted external issuer — typically a projected service-account token — and needs no secret of its own. The pod spec is all it takes:

  ```yaml
  volumes:
    - name: ostrel-token
      projected:
        sources:
          - serviceAccountToken: { path: token, audience: ostrel, expirationSeconds: 3600 }
  containers:
    - name: worker
      env:
        - { name: OSTREL_ENDPOINT, value: "http://ostrel-internal.ostrel.svc:7700" }
      volumeMounts:
        - { name: ostrel-token, mountPath: /var/run/secrets/ostrel, readOnly: true }
  ```

- **Client secret**: a registered secret, stored by Ostrel as an argon2id hash (`ostrel secret hash`).
- **Private-key JWT**: the client signs its own assertion with a registered public key.

## SDK configuration

Every SDK reads the same environment variables; programmatic configuration overrides them.

| Setting | Env var | Default |
|---|---|---|
| endpoint | `OSTREL_ENDPOINT` | — (required), e.g. `http://ostrel.ostrel.svc:7700` |
| token endpoint | `OSTREL_TOKEN_ENDPOINT` | `<endpoint>/oauth2/token` |
| auth method | `OSTREL_AUTH` | `federation` if the assertion file exists, else error |
| federation assertion file | `OSTREL_CLIENT_ASSERTION_FILE` | `/var/run/secrets/ostrel/token` |
| client id | `OSTREL_CLIENT_ID` | optional for federation |
| client secret | `OSTREL_CLIENT_SECRET` | for `client_secret` |
| private key | `OSTREL_PRIVATE_KEY` (the private JWK) or `OSTREL_PRIVATE_KEY_FILE` (a file holding it) [SD name of the variable] (+ `OSTREL_KEY_ID`) | for `private_key_jwt`, which also needs the client id; the SDK signs a new assertion for every token request ([ADR 0584](../adr/0584-the-sdk-signs-a-private-key-jwt-assertion-for-every-token-request-with-a-jwk-read-when-the-client-is-configured.md)) |
| TLS | `OSTREL_TLS_CA_FILE` | system roots / plaintext inside the mesh |

The SDK reads the certificate authority file again on its own clock, so a renewed authority is picked up without a restart; a file it cannot use leaves the one in use, and calls in flight are not touched.

So in the pod above, connecting from Rust is one line:

```rust
let ostrel = Client::from_env().await?;
```

## End-user authentication

A call can be made on behalf of a user: the Caller passes the user's JWT (from any configured OIDC issuer), Ostrel validates it as a resource server and extracts identity attributes (`user.subject`, `user.tenant`, `user.scopes`, …) through CEL mappings. Those attributes are what per-op authorization rules and quota keys see. In the SDK: `.on_behalf_of(user_jwt)`; over HTTP: the `Ostrel-On-Behalf-Of` header, or `Authorization: Bearer <user JWT>` directly on a listener without client auth.

## Calling over HTTP

The HTTP edge is plain enough for curl. A synchronous request-response call:

```sh
curl -X POST https://api.acme.com/v1/ops/acme.orders.v1.Orders/Create \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -H 'Idempotency-Key: o-42' \
  -d '{"orderId": "o-42", "tenantId": "t-1", "items": [{"sku": "s-1", "quantity": 2}]}'
```

JSON is transcoded to protobuf against the op's contract (Responders always receive protobuf); the answer is the response message, or an RFC 9457 problem document carrying the outcome and any declared application error. Useful headers: `Ostrel-Timeout` and `Ostrel-Max-Attempts` tighten the op's policy (never loosen), `Ostrel-Call-Id` on every response names the call.

A synchronous request waits for its call up to the listener's `max_sync_wait` (60 s by default) or the call's deadline, whichever is first. A call that is still going then is answered `202 Accepted` with a `Location` — read it as the async flow below does — so a long call needs no special request, only a client that follows `Location`. Send `Idempotency-Key` on an op that takes its key from a header; on an op whose key is a request field the header is ignored, as on gRPC, and the same request sent over either edge attaches to the same call.

Long calls, asynchronously:

```sh
curl -X POST …/v1/ops/acme.orders.v1.Orders/Export \
  -H "Authorization: Bearer $TOKEN" -H 'Prefer: respond-async' -d '{}'
# → 202 Accepted, Location: /v1/calls/c_01J…

curl -H "Authorization: Bearer $TOKEN" -H 'Prefer: wait=30' …/v1/calls/c_01J…   # long-poll the status
curl -N -H "Authorization: Bearer $TOKEN" …/v1/calls/c_01J…/events              # or follow progress/final over SSE
curl -X POST -H "Authorization: Bearer $TOKEN" …/v1/calls/c_01J…:cancel -d '{"reason": "user aborted"}'
```

A Broadcast op answers one document, `{"outcome": …, "branches": […]}`, with `Accept: application/json` (a Broadcast that outlasts `max_sync_wait` is answered `202` like any call), the protobuf `ostrel.gateway.v1.Final` with `Accept: application/x-protobuf`, and `branch` events then `final` with `Accept: text/event-stream`.

A request-stream op streams its items as server-sent events — `POST` the request with `Accept: text/event-stream` and read `item`, `progress` and `final` events; backpressure flows from how fast the response body is drained ([§24.5](../spec/24-edge-http.md)). The data of every event is JSON, whatever the request was. A request-stream cannot be resumed or followed from another request: a client that leaves cancels the call, and a node that drains ends the stream with `final` and `STREAM_INTERRUPTED`. The events of any other call, read at `/events`, end with `event: reconnect` and the call id when the node drains: open `/events` again, and the call is where it was.

### From a browser

A listener with a `cors` block answers a browser's preflight `OPTIONS` without authentication and names the `Ostrel-*` response headers and `Location` as readable, so a page holding only a user token can make the same calls. Credentials are never allowed cross-site: a user token travels in `Authorization`, and there are no cookies.

## What the SDK handles for you

- **Reconnection** with exponential backoff and jitter.
- **Re-attach**: a unary call whose stream breaks after acceptance (a node died, a rollout moved it) is re-attached on a new connection with the same call id — the application never notices. A break before acceptance is resubmitted only when the op's idempotency makes that safe.
- **Session resume**: a Responder that reconnects re-binds its registrations and in-flight attempts; running Handlers keep running.
- **Keepalives** at every layer, so a dead node is detected even behind proxies that terminate HTTP/2 pings.
- **Token refresh** and re-auth on open Sessions.

What the SDK never does is retry a call on its own judgment — retries are policy, declared in the contract and enforced by Ostrel ([§13](../spec/13-retries-redelivery.md)).

## Tracing from the SDK

The SDK uses the OpenTelemetry API and nothing else of OpenTelemetry: it reads the process-wide tracer provider and the current context, and never installs, replaces or shuts down a provider. Install your own provider (with an OTLP exporter, or any other) before you connect; with none installed, the SDK's spans are no-ops, and the context your application already has is passed on as it is.

- **As a caller**, the SDK starts an `ostrel.call {op}` span (CLIENT) as a child of your current span and sends its context, and the baggage, with the call in `traceparent`, `tracestate` and `baggage`. The span carries the system, the op and the call id, and ends as an error if the call fails. Make the call inside your own span, and the trace is yours from the first span to the Responder's.
- **As a Responder**, the SDK runs each handler under an `ostrel.handle {op}` span (CONSUMER) that is a child of the attempt span the node names in the invocation; a handler that panics or is dropped ends it as an error. Calls the handler makes are children of that span, and the baggage it received passes on unchanged.
- **What it never does**: put a payload or a token in a span, or touch the global provider. Its spans follow the sampling decision of the context they are started in, so a call whose trace is not sampled exports nothing from the SDK and nothing from the nodes.
- A streaming call's `ostrel.call` span lasts as long as its stream, and a plain re-attach sends the context current where it is made ([ADR 0638](../adr/0638-the-span-of-a-streaming-call-lasts-as-long-as-its-stream-and-a-plain-attach-carries-the-current-context.md)); there is no span for each item or credit ([ADR 0803](../adr/0803-a-span-is-not-built-for-each-item-or-credit-of-a-stream-and-stays-so-unless-a-consumer-of-traces-asks.md)).
