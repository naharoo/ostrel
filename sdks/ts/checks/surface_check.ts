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
