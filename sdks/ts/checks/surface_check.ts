// Written against the built runtime, as a package outside it. Nothing is cast: each `@ts-expect-error` must be an error,
// and each `Equal` must hold, or `tsc` fails.
import * as sdk from '@naharoo/ostrel-sdk';
import { create } from '@bufbuild/protobuf';
import * as pb from './.gen/acme/orders/v1/orders_pb.js';

type Equal<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;
const holds = <T extends true>(_proof?: T): void => undefined;

const create_ = sdk.unaryOp({
  id: 'acme.orders.v1.Orders/Create',
  contentHash: 'sha256:00',
  requestType: 'acme.orders.v1.CreateOrderRequest',
  request: pb.CreateOrderRequestSchema,
  response: pb.CreateOrderResponseSchema,
  errors: { decode: () => undefined, encode: (error: never) => error },
});

type Res = pb.CreateOrderResponse;
type R = sdk.Result<Res, never>;

declare const ostrel: sdk.Ostrel;
declare const flag: boolean;
const request = create(pb.CreateOrderRequestSchema, { orderId: 'a' });

export async function throwOnErrorTypes(): Promise<void> {
  const absent = await ostrel.call(create_, request);
  holds<Equal<typeof absent, R>>();
  const empty = await ostrel.call(create_, request, {});
  holds<Equal<typeof empty, R>>();
  const off = await ostrel.call(create_, request, { throwOnError: false });
  holds<Equal<typeof off, R>>();
  const on = await ostrel.call(create_, request, { throwOnError: true });
  holds<Equal<typeof on, Res>>();

  const kept = { throwOnError: true } as const;
  const keptOn = await ostrel.call(create_, request, kept);
  holds<Equal<typeof keptOn, Res>>();

  // `const opts = { throwOnError: true }` widens to `boolean`: the call may throw, so it is either.
  const widened = { throwOnError: true };
  const either = await ostrel.call(create_, request, widened);
  holds<Equal<typeof either, Res | R>>();
  const unknownFlag = await ostrel.call(create_, request, { throwOnError: flag });
  holds<Equal<typeof unknownFlag, Res | R>>();

  // @ts-expect-error a call that throws answers the response, never the result
  const wrongOn: R = await ostrel.call(create_, request, { throwOnError: true });
  // @ts-expect-error a call that does not throw answers the result, never the response
  const wrongOff: Res = await ostrel.call(create_, request);
  // @ts-expect-error a widened `throwOnError` may throw, so it is not the result alone
  const wrongWidened: R = await ostrel.call(create_, request, widened);
  // @ts-expect-error nor is it the response alone
  const wrongWidenedToo: Res = await ostrel.call(create_, request, widened);
  void [wrongOn, wrongOff, wrongWidened, wrongWidenedToo];
}

export async function startAndAttachTypes(): Promise<void> {
  const started = await ostrel.start(create_, request);
  holds<Equal<typeof started, sdk.Result<sdk.CallHandle<Res, never, sdk.CallOptions>, never>>>();
  const handle = await ostrel.start(create_, request, { throwOnError: true });
  const finished = await handle.result();
  holds<Equal<typeof finished, Res>>();
  const attached = await ostrel.attach(create_, 'c_x', { throwOnError: true });
  if (attached.running) {
    holds<Equal<typeof attached.handle.callId, string>>();
  } else {
    holds<Equal<typeof attached.outcome, Res>>();
  }
  // @ts-expect-error a started call that does not throw is a result, not a handle
  const notAHandle: sdk.CallHandle<Res, never, sdk.CallOptions> = await ostrel.start(
    create_,
    request,
  );
  void notAHandle;
}

export async function opShapeTypes(): Promise<void> {
  const broadcast = sdk.broadcastOp({
    id: 'acme.orders.v1.Orders/Create',
    contentHash: 'sha256:00',
    requestType: 'acme.orders.v1.CreateOrderRequest',
    request: pb.CreateOrderRequestSchema,
    response: pb.CreateOrderResponseSchema,
    errors: { decode: () => undefined, encode: (error: never) => error },
  });
  // @ts-expect-error a broadcast op is not called as a unary one
  await ostrel.call(broadcast, request);
  // @ts-expect-error a unary op is not called as a broadcast
  await ostrel.collect(create_, request);
}

export function optionTypes(): void {
  // @ts-expect-error an option the runtime does not have
  void ostrel.call(create_, request, { retries: 3 });
  // @ts-expect-error `throwOnError` is a boolean
  void ostrel.call(create_, request, { throwOnError: 'yes' });
}

const spec = {
  contentHash: 'sha256:00',
  requestType: 'acme.orders.v1.CreateOrderRequest',
  request: pb.CreateOrderRequestSchema,
  response: pb.CreateOrderResponseSchema,
  errors: { decode: () => undefined, encode: (error: never) => error },
} as const;
const watch = sdk.requestStreamOp({ id: 'acme.feed.v1.Feed/Watch', ...spec });
const sync = sdk.streamRequestOp({ id: 'acme.feed.v1.Feed/Sync', ...spec });
const chat = sdk.channelOp({ id: 'acme.feed.v1.Feed/Chat', ...spec });
const announce = sdk.broadcastOp({ id: 'acme.notices.v1.Notices/Announce', ...spec });
type Req = pb.CreateOrderRequest;

export async function requestStreamTypes(): Promise<void> {
  const stream = ostrel.requestStream(watch, request);
  holds<Equal<typeof stream, sdk.ServerStream<Res, never>>>();
  for await (const item of stream) {
    holds<Equal<typeof item, Res>>();
  }
  const ended = await stream.result();
  holds<Equal<typeof ended, sdk.Result<void, never>>>();
  const id = await stream.callId();
  holds<Equal<typeof id, string | undefined>>();
  await stream.cancel('why');
  // @ts-expect-error the result of a request stream is the end of the call, not a response
  const asResponse: sdk.Result<Res, never> = await stream.result();
  void asResponse;
  // @ts-expect-error a unary op is not opened as a request stream
  ostrel.requestStream(create_, request);
  // @ts-expect-error a channel op is not opened as a request stream
  ostrel.requestStream(chat, request);
}

export async function streamRequestTypes(): Promise<void> {
  const stream = ostrel.streamRequest(sync, { timeoutMs: 1 }, request);
  holds<Equal<typeof stream, sdk.ClientStream<Req, Res, never>>>();
  await stream.send(request);
  await stream.close();
  const response = await stream.result();
  holds<Equal<typeof response, sdk.Result<Res, never>>>();
  // @ts-expect-error an item is of the request type of the op
  await stream.send(create(pb.CancelOrderRequestSchema));
  // @ts-expect-error a request stream op is not opened as a stream request
  ostrel.streamRequest(watch);
}

export async function channelTypes(): Promise<void> {
  const channel = ostrel.channel(chat);
  holds<Equal<typeof channel, sdk.BidiStream<Req, Res, never>>>();
  await channel.send(request);
  for await (const item of channel) {
    holds<Equal<typeof item, Res>>();
  }
  const ended = await channel.result();
  holds<Equal<typeof ended, sdk.Result<void, never>>>();
  // @ts-expect-error an item is of the request type of the op
  await channel.send(create(pb.CancelOrderRequestSchema));
  // @ts-expect-error a stream request op is not opened as a channel
  ostrel.channel(sync);
}

export async function broadcastTypes(): Promise<void> {
  const branches = await ostrel.branches(announce, request);
  holds<Equal<typeof branches, sdk.Branches<Res, never>>>();
  holds<Equal<typeof branches.callId, string>>();
  for await (const branch of branches) {
    holds<Equal<typeof branch, sdk.BranchResult<Res, never>>>();
    holds<Equal<typeof branch.responder, string>>();
  }
  const collected = await ostrel.collect(announce, request, { throwOnError: true });
  holds<Equal<typeof collected, sdk.Collected<Res, never>>>();
  holds<Equal<typeof collected.decided, boolean>>();
  holds<Equal<typeof collected.callId, string | undefined>>();
  holds<Equal<typeof collected.outcome, sdk.Result<Res, never>>>();
  // @ts-expect-error a unary op is not called as a broadcast
  await ostrel.branches(create_, request);
  // @ts-expect-error a broadcast is collected, never answered as a result
  const asResult: sdk.Result<Res, never> = await ostrel.collect(announce, request);
  void asResult;
}

export function sendErrorTypes(): void {
  holds<Equal<sdk.StreamSendError['kind'], 'larger_than_the_window' | 'ended' | 'closed'>>();
}

export function responderSurface(): void {
  declare_responder();
}

declare const handlers: sdk.Handlers;
declare const ctxOf: sdk.Ctx;

function declare_responder(): void {
  const serve = ostrel.serve(handlers).group('billing').capacity(2).label('zone', 'a');
  holds<Equal<typeof serve, sdk.Serve>>();
  const ready = serve.ready();
  holds<Equal<typeof ready, sdk.Ready>>();
  holds<Equal<ReturnType<typeof serve.run>, Promise<void>>>();
  holds<Equal<ReturnType<typeof serve.runUntil>, Promise<void>>>();
  holds<Equal<ReturnType<typeof ready.wait>, Promise<void>>>();
  holds<Equal<ReturnType<typeof ctxOf.cancelled>, Promise<sdk.Cancelled>>>();
  // @ts-expect-error a responder is given handlers, not a request
  ostrel.serve(request);
  // @ts-expect-error a capacity is a number
  serve.capacity('two');
  // @ts-expect-error a label has a name and a value
  serve.label('zone');
  // @ts-expect-error a responder is built by an Ostrel, which gives it what it serves through
  new sdk.Serve();
}
