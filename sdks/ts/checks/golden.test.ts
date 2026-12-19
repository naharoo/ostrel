// The golden stub of the shared orders contract, driven through the built runtime against a scripted gateway: the stub's
// own op values (ids, content hash, key field) are what reach the wire.
import { create, toBinary } from '@bufbuild/protobuf';
import { afterEach, describe, expect, it } from 'vitest';

import { connect, type Environment } from '@naharoo/ostrel-sdk';

import { bounded } from '../packages/sdk/src/testing/bounded.js';
import { accepted, completed, decodeOf } from '../packages/sdk/src/testing/frames.js';
import { ManualTime } from '../packages/sdk/src/testing/manual-time.js';
import { ScriptedPeer } from '../packages/sdk/src/testing/scripted-peer.js';
import { InvokeClientFrameSchema } from '../packages/sdk/src/wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { CONTENT_HASH, OrdersClient } from './.gen/acme/orders/v1/orders_ostrel.js';
import * as pb from './.gen/acme/orders/v1/orders_pb.js';

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

function environmentOf(port: number): Environment {
  const vars: Record<string, string> = {
    OSTREL_ENDPOINT: `http://127.0.0.1:${String(port)}`,
    OSTREL_AUTH: 'client_secret',
    OSTREL_CLIENT_ID: 'billing',
    OSTREL_CLIENT_SECRET: 's3cr3t',
  };
  return { var: (key) => vars[key], fileExists: () => false, readFile: () => '' };
}

const tokenSource = {
  readFile: () => Promise.reject(new Error('no file')),
  ask: () =>
    Promise.resolve({
      status: 200,
      body: Buffer.from(JSON.stringify({ access_token: 't', expires_in: 300 })),
    }),
};

describe('the golden stub of the orders contract', () => {
  it('calls its op as the contract names it, with its content hash and the key of the request, and reads the response', async () => {
    const node = await ScriptedPeer.start();
    cleanups.push(() => node.stop());
    const ostrel = await connect(
      {},
      { environment: environmentOf(node.port), tokenSource, time: new ManualTime().time() },
    );
    const orders = new OrdersClient(ostrel);
    const calling = orders.create(
      create(pb.CreateOrderRequestSchema, { orderId: 'o-1', sku: 'x' }),
    );
    const arrived = await bounded('the stream', node.nextStream());
    const frame = decodeOf(
      InvokeClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect(frame.frame).toMatchObject({
      case: 'header',
      value: {
        op: 'acme.orders.v1.Orders/Create',
        descriptorHash: CONTENT_HASH,
        idempotencyKey: '',
      },
    });
    arrived.open();
    arrived.write(accepted());
    arrived.write(
      completed(
        toBinary(
          pb.CreateOrderResponseSchema,
          create(pb.CreateOrderResponseSchema, { orderId: 'o-1' }),
        ),
      ),
    );
    expect(await bounded('the call', calling)).toMatchObject({
      ok: true,
      value: { orderId: 'o-1' },
    });
  });

  it('refuses a request whose key field is empty before anything is sent', async () => {
    const node = await ScriptedPeer.start();
    cleanups.push(() => node.stop());
    const ostrel = await connect(
      {},
      { environment: environmentOf(node.port), tokenSource, time: new ManualTime().time() },
    );
    const outcome = await new OrdersClient(ostrel).create(create(pb.CreateOrderRequestSchema, {}));
    expect(outcome).toMatchObject({
      ok: false,
      failure: { code: 'REJECTED', rejectReason: 'INVALID_ARGUMENT', executed: 'no' },
    });
    expect(node.streamsReceived).toBe(0);
  });
});
