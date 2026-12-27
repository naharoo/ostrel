---
name: ostrel-clients
description: "Author Ostrel protobuf contracts and build applications against an Ostrel gateway: ostrel.op policy options, contract check/push and CI publication, protoc-gen-ostrel code generation, the Rust/Java/TypeScript/Python SDKs (callers, responders, streams, broadcast, testkits), and the plain HTTP+SSE edge. Use when writing or reviewing an Ostrel contract, generating stubs, or writing code that calls or serves Ostrel operations."
license: Apache-2.0
metadata:
  version: "0.3.0"
  author: naharoo
---

# Ostrel clients: contracts, code generation, SDKs

Ostrel is an RPC gateway. A **Caller** invokes an operation (**op**) by name; a **Responder** serves it; Ostrel sits between them and enforces the **contract**, a protobuf package whose ops carry their own policy (timeout, delivery, retries, idempotency, authorization, quotas, streams) in the `ostrel.op` option. Callers never learn where a Responder runs, retries and deduplication are declared in the contract and run inside Ostrel, and a call survives a node restart. An op has one of four exchange patterns (request-response, request-stream, stream-request, channel) and dispatches either to one Responder of one group (unicast) or to one Responder in every group (**Broadcast**, with a Collect Policy). Responders register in named **groups**; instances of a group are one load-balanced pool.

**Written for Ostrel v0.3.0.**

Before you advise or generate, check what is deployed: ask the user for the gateway's version (`ostrel version`, or the image tag). Contract options, rule codes, SDK APIs and codegen parameters can differ in another version: on a mismatch the docs of the version the cluster runs NOW (the deployed one, not an upgrade target) win over this skill: fetch `docs/guide/contracts.md`, `docs/spec/08-contracts-idl.md`, `docs/spec/10-op-policy.md` and `docs/spec/30-sdks-codegen.md` from github.com/naharoo/ostrel at the tag of that deployed version. The pinned tag note: the files of the version this skill was written for are at
`https://raw.githubusercontent.com/naharoo/ostrel/v0.3.0/docs/guide/contracts.md`
(and likewise for the other paths); replace the tag for another version. SDKs and stubs must match the gateway version line (a gateway accepts SDK minors within its support window).

## Safety rule (read first)

`ostrel contract push` **mutates the shared Registry**: every node, Caller and Responder sees the new revision within seconds, and an accepted revision is immutable. Therefore:

- Generate contracts and code, run `ostrel contract check`, `ostrel contract check --offline`, `buf lint`/`buf build` and local tests freely.
- **Confirm with the user before any `ostrel contract push` to a shared cluster**, saying the package, the cluster and what changes. Never use `--force` (it overrides breaking-change refusals; admin only) without an explicit instruction.
- Check and push from CI need the cluster's `registry.ownership` rule and no `roles` entry (the rule alone authorizes both; see `references/registry.md`). Cluster-side configuration (issuers, ownership, listeners, caps) belongs to the operator: show them the YAML, do not apply it. The companion skill `ostrel-ops` covers it.
- Tokens and secrets (`OSTREL_TOKEN`, `OSTREL_CLIENT_SECRET`, private keys, a user's JWT) are the user's: reference them by environment variable, never write a value into a file, a command line or your answer, and never print them. `ostrel keygen` and `ostrel secret hash` print or read secret material: the user runs them, not you.
- Ostrel's control port (Admin API, `contract check|push`, `ostrel ctl`, UI) exists only on a node configured with an `auth.control` section (an `ostrel dev` node serves it on loopback without a login). Do not assume a cluster has it.

## Ask before you start

1. Which language(s) and runtime versions? Is the work a new contract, a change to one, or only a Caller/Responder?
2. Is there a contract repository, and does it already use `buf` or `protoc`? Where does `ostrel/options.proto` come from?
3. What cluster will it run against (version, listeners and their `expose` labels, the issuer's user attributes for `authz` rules, the caps, whether payload encryption exists)? A contract valid on one cluster can fail on another because the cluster's config is part of validation.
4. Who is allowed to call and to serve each op (authorization is **deny by default** on a cluster that sets no defaults)?
5. For each op: can it run twice? How long does it take? Does a Caller need to disconnect, watch progress or cancel?

## The workflow

1. **Obtain `ostrel/options.proto`**, matching the deployed version, and vendor it into the contract repository (for example `vendor/ostrel/options.proto`) so `import "ostrel/options.proto";` resolves. The raw file of the version this skill was written for:
   `https://raw.githubusercontent.com/naharoo/ostrel/v0.3.0/crates/ostrel-gateway-proto/proto/ostrel/options.proto`
   Take the path **`crates/ostrel-gateway-proto/proto/ostrel/options.proto`**: the repository's `proto/ostrel/options.proto` is a git symlink whose raw fetch returns the link text, not the file. `assets/options.proto` in this skill is an offline snapshot of the same file; prefer the fetch for the deployed version.
2. **Write the contract** (below; `references/contracts.md` for every option).
3. **Check it**: `ostrel contract check --package <pkg> -I <dir> ... <files>` against the real cluster (reads), or `--offline` with the cluster's config file. Fix every error by its rule code (`references/registry.md`).
4. **Generate code** (`references/codegen.md`): messages with the language's generator and stubs with `protoc-gen-ostrel`.
5. **Implement** the Caller and Responder with the SDK (`references/sdk-<lang>.md`).
6. **Test** with the language's testkit against a real node; assert on outcomes, never on timing.
7. **Publish** from CI after review (`references/registry.md`); the push is the step that needs the user's confirmation.

## Contract essentials

```proto
syntax = "proto3";
package acme.orders.v1;                       // must end in a major version: v1, v2, v2beta1

import "ostrel/options.proto";

service Orders {
  option (ostrel.service_defaults) = {        // applies to every op unless the op sets the field
    timeout: "30s"
    authz: { serve: "client.labels.team == 'orders'" }     // CEL: who may serve these ops
  };

  rpc Create(CreateOrderRequest) returns (CreateOrderResponse) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE                 // redeliver if a Responder dies mid-attempt (default AT_MOST_ONCE)
      idempotency: { key_field: "order_id" window: "24h" scope: "tenant" }   // required by AT_LEAST_ONCE
      retry: {
        max_attempts: 3
        backoff: { initial: "200ms" multiplier: 2.0 max: "10s" jitter: FULL }
        retry_on: [NO_RESPONDERS, OVERLOADED, APP_ERROR_RETRYABLE, RESPONDER_LOST]
      }
      errors: ["OrderAlreadyExists", "InsufficientStock"]   // declared errors, typed to the Caller
      authz: { call: "'orders.write' in user.scopes && user.tenant == request.tenant_id" }
      expose: ["internal", "public"]
    };
  }
  rpc Export(ExportRequest) returns (ExportResponse) {
    option (ostrel.op) = { timeout: "45m" progress_interval: "60s" idempotency: { key_header: true } };   // long job: attach, detach, progress; the key enables cancel-by-key
  }
  rpc Watch(WatchRequest) returns (stream OrderEvent) {
    option (ostrel.op) = { timeout: "4h" stream: { window_items: 128 idle_timeout: "10m" } };
  }
  rpc QuoteAll(QuoteRequest) returns (QuoteResponse) {
    option (ostrel.op) = { dispatch: BROADCAST collect: { policy: QUORUM quorum: 2 } timeout: "5s" };
  }
}
```

- **Policy layers** (each overrides the one before): built-in defaults, cluster defaults, `service_defaults`, the op's `ostrel.op`, group overrides, Caller tightening. A layer never unsets a field. A **Caller can only tighten**: a shorter timeout, fewer attempts, a shorter wait; never loosen, never change delivery or dispatch. The cluster's `caps` bound many values.
- **Most-used options**: `timeout` (overall deadline, default 30 s); `delivery` (AT_MOST_ONCE never redelivers a possibly started attempt; AT_LEAST_ONCE needs idempotency and idempotent Handlers); `idempotency` (`key_field` from the request, or `key_header` out-of-band, with `window` and a CEL `scope` over identity only); `retry` (`max_attempts`, backoff, `retry_on`); `errors` (declared error message types); `authz.call` / `serve` / `cancel` (CEL, deny by default on a cluster that sets no defaults); `expose` (visibility labels that decide which listeners carry the op; default `internal`); `wait_for_responder` (ride out a Responder rollout); `progress_interval` (at least 5 s; the Handler must report within it); `dispatch` + `collect` (Broadcast); `group_selection` (`ANY`, `PREFERRED`, `TARGETED`); `stream` (flow-control windows, idle timeout); `quotas`; `result_retention`.
- **`executed` tells whether repeating is safe**: `YES` (a Handler ran), `NO` (nothing ran), `UNKNOWN` (a Handler may have run). Any op a Caller may repeat after an `UNKNOWN` needs an idempotency key, but the key only dedups while the record lives: after `RESPONDER_LOST`, `RESPONDER_FAILED` or `INTERNAL` the record is deleted, and after `DEADLINE_EXCEEDED` or `CANCELLED` it is released once the attempt stops (unless a late result lands), so a repeat can run the Handler again: `executed` is the signal and the Handler must be idempotent too. Declared errors reach the Caller typed; any other Handler failure ends the attempt `RESPONDER_FAILED` and never leaks internals.
- A **breaking change needs a new package** (`acme.orders.v2`, served side by side); removing a field means `reserved` both its number and its name. Within a major version the Registry refuses breaking changes.
- All 25 options with defaults and interactions: `references/contracts.md`. Rule codes, breaking-change codes and CI: `references/registry.md`.

## Code generation in one screen

Messages come from each language's own generator; Ostrel stubs (typed client, Handler interface, declared-error unions, op constants, embedded descriptor and hash) come from `protoc-gen-ostrel`, which is the `ostrel` binary under that file name (a symlink). Parameters: `lang=rust|java|ts|python` (required), `rust_messages_path=crate::pb` (Rust, required), `java_package=...` (Java), `ts_import_extension=.js|none`, `python_package=...`.

```sh
protoc -Iproto -Ivendor --plugin=protoc-gen-ostrel=tools/protoc-gen-ostrel \
  --python_out=gen --pyi_out=gen --ostrel_out=lang=python:gen proto/acme/orders/v1/orders.proto
```

Use `protoc` for a plain build, a `buf.gen.yaml` local plugin (`local: protoc-gen-ostrel`, `opt: [lang=ts]`) where the project uses `buf`, and for Rust `ostrel-codegen`'s `StubServiceGenerator` in `build.rs` with no external binary. Generated code declares the SDK runtime range it needs and embeds the contract hash; a mismatch fails at build or import, so regenerate when the SDK version moves. Do not edit generated files. Detail and per-language invocations: `references/codegen.md`.

## SDKs at a glance

| | Rust | Java | TypeScript | Python |
|---|---|---|---|---|
| Install | `cargo add ostrel-sdk` (+ `prost`, `tokio`) | `io.github.naharoo:ostrel-sdk` | `npm i @naharoo/ostrel-sdk @bufbuild/protobuf` | `pip install ostrel` |
| Minimum runtime | stable Rust (see the crate's `rust-version`) | Java 21 | Node 22 | Python 3.11 |
| Connect | `Client::from_env().await?` | `Ostrel.fromEnvironment()` | `await connect()` | `await Ostrel.connect(Config.from_env())` |
| Calls | typed builder, `.await` | blocking (virtual threads) + `...Async` | `await client.op(req, opts)` returning a result union (or `throwOnError`) | `await client.op(req, **opts)` raising typed errors |
| Testkit | in-repo, unpublished (in-process node) | `io.github.naharoo:ostrel-testkit` (Testcontainers) | `@naharoo/ostrel-testkit` (docker CLI) | `ostrel[testkit]` (Testcontainers) |

Every SDK reads the same environment: `OSTREL_ENDPOINT` (required; the gRPC listener, e.g. `http://ostrel.ostrel.svc:7700`), `OSTREL_AUTH` (`federation` | `client_secret` | `private_key_jwt`; default `federation` when the assertion file exists), `OSTREL_CLIENT_ASSERTION_FILE` (default `/var/run/secrets/ostrel/token`, the projected service-account token), `OSTREL_CLIENT_ID`, `OSTREL_CLIENT_SECRET`, `OSTREL_PRIVATE_KEY` or `OSTREL_PRIVATE_KEY_FILE` (+ `OSTREL_KEY_ID`), `OSTREL_TOKEN_ENDPOINT` (default `<endpoint>/oauth2/token`), `OSTREL_TLS_CA_FILE`. Token refresh and reconnection are automatic; a unary call whose connection breaks after acceptance re-attaches transparently; the SDK never retries on its own judgment. On Kubernetes the recommended auth is federation: a projected service-account token with audience `ostrel`, no secret in the pod.

Every SDK offers the same shapes: a plain call, per-call options (`on_behalf_of` for an end user's JWT, tighter timeout, idempotency key, target group, metadata, progress callback), `start` / `attach` / `detach` / `cancel` for long calls, Broadcast `branches` and `collect`, streams with credit flow control (never retried, `STREAM_INTERRUPTED` on a break), and on the Responder side a Handler per service served with `serve(...).group(..).capacity(..).drain_timeout(..).label(..)` (`only` narrows to some ops; `and_serve` adds another contract). Read **`references/sdk-<lang>.md` for the language you are working in**: it has the exact API, a worked caller, Responder and test.

## Calling without an SDK

The HTTP + SSE edge is plain enough for curl and browsers: `POST /v1/ops/{package}.{Service}/{Method}` with a JSON body (proto3 JSON mapping), `Authorization: Bearer <token>`, optional `Idempotency-Key`, `Ostrel-Timeout`, `Ostrel-Max-Attempts`. Default is synchronous (waits up to `max_sync_wait`, 60 s by default, then answers `202` with a `Location`); `Prefer: respond-async` returns `202` at once; `GET /v1/calls/{id}` (with `Prefer: wait=N`) polls; `GET /v1/calls/{id}/events` streams `progress` / `final` as SSE; `POST /v1/calls/{id}:cancel` and `POST /v1/ops/{op}:cancel` (by idempotency key) cancel. It cannot call stream-request or channel ops. Failures are `application/problem+json` carrying the outcome and `executed`. Details, headers, status codes, CORS and worked curl: `references/http-edge.md`.

## Which reference to read

- `references/contracts.md`: writing or reviewing a contract; every `ostrel.op` option, defaults, CEL environments, declared errors, idempotency and retry interactions.
- `references/registry.md`: `contract check` / `push` flags, why a push was refused (rule and breaking-change codes), versioning, revisions and diffs, GitHub Actions OIDC publication with a workflow example.
- `references/codegen.md`: producing stubs with `protoc`, `buf` or Rust's `build.rs`; plugin parameters; what is generated; hash and runtime-range mismatches.
- `references/sdk-rust.md`, `references/sdk-java.md`, `references/sdk-ts.md`, `references/sdk-python.md`: calling, serving and testing in that language.
- `references/http-edge.md`: calling from curl, scripts or a browser; async calls, SSE, cancel, problem+json, CORS.
- `assets/options.proto`: offline snapshot of `ostrel/options.proto`.

Deploying, configuring or operating the gateway itself (listeners, auth issuers, caps, the Backend — Redis or Postgres —, upgrades) is the companion skill `ostrel-ops`. For the full normative text of anything here, fetch the named `docs/spec/` file from github.com/naharoo/ostrel at the tag matching the deployed version.
