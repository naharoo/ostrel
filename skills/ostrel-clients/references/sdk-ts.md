# TypeScript SDK

Node 22 or later, ESM. Package `@naharoo/ostrel-sdk` (the caller and responder runtime) and `@naharoo/ostrel-testkit`; messages come from `@bufbuild/protobuf` v2 (protobuf-es). Streams are `AsyncIterable`s; handlers are async functions. The four SDK references are parallel: install, connect, call, serve, test. For the normative shape fetch `docs/spec/30-sdks-codegen.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [Install](#install)
- [Connect and configuration](#connect-and-configuration)
- [Calling ops](#calling-ops)
- [Serving ops](#serving-ops)
- [Testing](#testing)
- [Notes](#notes)

## Install

```sh
npm install @naharoo/ostrel-sdk @bufbuild/protobuf
npm install --save-dev @naharoo/ostrel-testkit @bufbuild/protoc-gen-es typescript
```

Generate messages with `protoc-gen-es` (`target=ts`, `import_extension=js`) and stubs with `--ostrel_out=lang=ts` (`references/codegen.md`, which has a complete `buf` setup); run `protoc-gen-es` on the vendored `ostrel/options.proto` as well, never excluding it, or `orders_pb.ts` imports an `options_pb.js` that does not exist and `tsc` fails; the stub `orders_ostrel.ts` sits beside `orders_pb.ts`. The stub asserts the SDK runtime range it needs: a mismatch fails at `tsc` and when the stub is imported. The package also exports `@naharoo/ostrel-sdk/raw` (the untyped layer; stubs need only the main entry).

## Connect and configuration

```ts
import { connect } from '@naharoo/ostrel-sdk';
import { OrdersClient } from './gen/acme/orders/v1/orders_ostrel.js';

const ostrel = await connect();                 // OSTREL_ENDPOINT + credentials; fetches the first token
const orders = new OrdersClient(ostrel);
```

`connect(settings?)` takes optional `Settings` (`endpoint`, `tokenEndpoint`, `auth`, `clientAssertionFile`, `clientId`, `clientSecret`, `privateKey`, `privateKeyFile`, `keyId`, `certificateAuthority`, `bounds`) that win over the environment; the value types (`Endpoint`, `ClientId`, `ClientSecret`, `PrivateKey`) validate their input. Tokens refresh automatically.

| Variable | Meaning | Default |
|---|---|---|
| `OSTREL_ENDPOINT` | gRPC listener, e.g. `http://ostrel.ostrel.svc:7700` | required |
| `OSTREL_TOKEN_ENDPOINT` | token endpoint | `<endpoint>/oauth2/token` |
| `OSTREL_AUTH` | `federation`, `client_secret`, `private_key_jwt` | `federation` if the assertion file exists, else error |
| `OSTREL_CLIENT_ASSERTION_FILE` | projected service-account token | `/var/run/secrets/ostrel/token` |
| `OSTREL_CLIENT_ID` / `OSTREL_CLIENT_SECRET` | client id; secret for `client_secret` | id optional for federation |
| `OSTREL_PRIVATE_KEY` or `OSTREL_PRIVATE_KEY_FILE`, `OSTREL_KEY_ID` | private JWK, or file holding it | for `private_key_jwt` (also needs the client id) |
| `OSTREL_TLS_CA_FILE` | CA bundle for a TLS endpoint | system roots; plaintext inside a mesh |

Never write a secret value into code or your answer; reference the variable.

## Calling ops

Call options (`sdk.CallOptions`): `onBehalfOf`, `timeoutMs` (tighten only), `metadata`, `targetGroup`, `idempotencyKey`, `onProgress`, `throwOnError`.

```ts
import { create } from '@bufbuild/protobuf';
import { CreateOrderRequestSchema } from './gen/acme/orders/v1/orders_pb.js';

const request = create(CreateOrderRequestSchema, { orderId: 'o-42', sku: 'sku-1', quantity: 1 });

// Default: a Result-like union; nothing throws for an ended call
const outcome = await orders.create(request, { timeoutMs: 10_000, onBehalfOf: userJwt });
if (outcome.ok) {
  console.log(outcome.value);                                  // the typed response
} else if (outcome.failure.kind === 'declared') {
  switch (outcome.failure.error.type) {                        // the op's declared errors, typed
    case 'InsufficientStock': break;
    case 'OrderAlreadyExists': break;
  }
} else {
  const f = outcome.failure;                                   // kind: 'ostrel'
  console.log(f.code, f.rejectReason, f.executed, f.attempts, f.retryAfterMs, f.detailCode, f.detail);
}

// Or throw instead: returns the response, throws OstrelCallError on any failure
const response = await orders.create(request, { throwOnError: true });
```

`executed` is `'yes' | 'no' | 'unknown'`: whether repeating is safe. A `key_field` op's stub refuses locally (`REJECTED / INVALID_ARGUMENT`, `executed: 'no'`) a request whose key field is empty.

Long calls: `const started = await orders.startCreate(request, opts)` returns a handle (or, without `throwOnError`, a Result of one) with `callId`, `result()`, `cancel(reason?)`, `detach()`. `const joined = await orders.attachCreate(callId, opts)` returns, like `start`, a `Result` (`{ok: true, value}` or `{ok: false, failure}`; without `throwOnError`) whose value is `{running: true, handle}` or `{running: false, outcome}`; with `throwOnError: true` the bare `{running, ...}` value comes back and a failure throws. `ostrel.cancel(callId, reason)` and `ostrel.callStatus(callId)` are untyped. Progress: `onProgress: (report) => ...` with `report.message`.

Broadcast ops: `await notices.announceBranches(request)` (read branches as they end) and `await notices.announceCollect(request)` (the decided call and its branches). Streams (never retried or recovered: `STREAM_INTERRUPTED`):

```ts
for await (const event of feed.watch(req)) { ... }        // request-stream: ServerStream<Item, E>, an AsyncIterable
const upload = feed.sync(opts, first);                    // stream-request: ClientStream<Item, Response, E>
const talk = feed.chat(opts, first);                      // channel: BidiStream<Item, Item, E>
```

Sending awaits credit; use the stream objects' methods from the stub's types (`send`, `close`, the response) as the generated signatures show.

## Serving ops

Implement the generated `OrdersHandler` interface (one method per op; return the response or `sdk.declared(...)`) and serve it:

```ts
import * as sdk from '@naharoo/ostrel-sdk';
import { ordersHandlers, type OrdersHandler } from './gen/acme/orders/v1/orders_ostrel.js';

const handler: OrdersHandler = {
  async create(ctx, request) {
    if (await store.exists(request.orderId)) {
      return sdk.declared(
        { type: 'OrderAlreadyExists', error: create(OrderAlreadyExistsSchema, { orderId: request.orderId }) },
        { message: 'duplicate', retryable: false },
      );
    }
    return create(CreateOrderResponseSchema, { orderId: await store.insert(request) });
  },
  async export(ctx, request) {
    const chunks = await store.chunks(request);
    for (const [i, chunk] of chunks.entries()) {
      if (ctx.isCancelled) throw ctx.cancelledError();
      await store.export(chunk);
      ctx.progress(Math.floor((i * 100) / chunks.length), 'exporting');
    }
    return create(ExportResponseSchema, {});
  },
};

await ostrel
  .serve(ordersHandlers(handler))
  .group('billing')
  .only([Orders.CREATE, Orders.EXPORT])        // optional subset (op id strings)
  .capacity(8)
  .drainTimeoutMs(60_000)
  .label('zone', 'eu-west-1a')
  .run();                                      // runUntil(abortSignal) stops on an AbortSignal; ready() signals acceptance
```

- A Handler returns the response message or `sdk.declared(error, { message, retryable })`; a thrown error that is not declared ends the attempt `RESPONDER_FAILED` (logged locally, sanitized detail sent). TypeScript rejects a declared error the op does not declare.
- `ctx` (`sdk.Ctx`): `callId`, `attempt`, `idempotencyKey`, `deadline` (a `Date`), `attemptDeadline`, `declaredErrors`, `client`, `user`, `tenant`, `metadata` (a `ReadonlyMap`), `forwardedToken`, `trace`, `signal` (an `AbortSignal` aborting when the attempt is stopped), `isCancelled`, `cancellation`, `cancelled()` (a promise), `cancelledError()`, `progress(percent | undefined, message)`.
- Streaming Handlers: `watch(ctx, request, out: sdk.Sender<Item>)`, `sync(ctx, items: sdk.Incoming<Item>)`, `chat(ctx, items, out)`.
- `.andServe(otherHandlers)`, `.logTo(log)`, `.responderLabel(..)` also exist. Wire `runUntil` to SIGTERM so a rollout drains; `drainTimeoutMs` must fit the platform's termination grace. `AT_LEAST_ONCE` Handlers must be idempotent (redelivery).

## Testing

`@naharoo/ostrel-testkit` starts a real node with the `docker` command line (the released image, or `OSTREL_IMAGE`) or a local binary (`OSTREL_BIN`); it never falls back from one to the other. It is ready only at the node's line `this node is ready`.

```ts
import { OstrelNode } from '@naharoo/ostrel-testkit';
import { DESCRIPTOR_SET, OrdersClient } from './gen/acme/orders/v1/orders_ostrel.js';

it('ends a call with no responder NO_RESPONDERS, not executed', async () => {
  const node = await OstrelNode.start();
  try {
    await node.push({ package: 'acme.orders.v1', descriptorSet: DESCRIPTOR_SET });
    const orders = new OrdersClient(await node.client());
    const result = await orders.create(request);
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.failure).toMatchObject({ code: 'NO_RESPONDERS', executed: 'no' });
  } finally {
    await node.stop();                                   // stopping twice is harmless
  }
});
```

`node.client({ clientId, settings })` returns a connected `Ostrel` (any client id is admitted by a dev node); `node.endpoint` and `node.controlUrl` are available; `node.push` throws `ContractRefused` naming the package when the descriptor set is refused. The kit's `responder()` helper is not wired in the current kit (it rejects): to test a Responder, call `.serve(...)` on the `Ostrel` that `node.client()` returns (untested by the project here), and call it through a second client. Use `vitest` or any runner; give each test its own node or share one per file.

## Notes

- Results versus exceptions: default is the union; `throwOnError: true` changes the return type to the bare response.
- 64-bit integers in messages are `bigint` (protobuf-es v2).
- Tracing uses the OpenTelemetry API only; install your own provider before `connect()`.
