// The example tests of the test kit: a caller of the generated `OrdersClient` against a real node the kit starts from
// the image `OSTREL_IMAGE` names. Each test starts a node of its own and stops it, whether it passed or not.
import { create } from '@bufbuild/protobuf';
import { afterEach, describe, expect, it } from 'vitest';

import { OstrelCallError, type Ostrel } from '@naharoo/ostrel-sdk';
import {
  NodeSourceError,
  NodeStartError,
  OstrelNode,
  type ClientOptions,
} from '@naharoo/ostrel-testkit';

import { DESCRIPTOR_SET, OrdersClient } from '../checks/.gen/acme/orders/v1/orders_ostrel.js';
import { CreateOrderRequestSchema } from '../checks/.gen/acme/orders/v1/orders_pb.js';

const UNKNOWN_CALL = 'c_0192e0a0-7b3c-7000-8000-000000000001';

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

async function startedNode(): Promise<OstrelNode> {
  const node = await OstrelNode.start();
  cleanups.push(() => node.stop());
  return node;
}

function clientOf(node: OstrelNode, options?: ClientOptions): Promise<Ostrel> {
  return node.client(options);
}

function request(orderId: string): ReturnType<typeof create<typeof CreateOrderRequestSchema>> {
  return create(CreateOrderRequestSchema, { orderId, sku: 'sku', quantity: 1 });
}

describe('the test kit, from the image a node is started from', () => {
  it('starts the node from the image it was told to, not from a binary or another image', async () => {
    const node = await startedNode();

    expect(node.source.kind).toBe('image');
    expect(node.source.describe).toBe(`OSTREL_IMAGE=${process.env['OSTREL_IMAGE'] ?? ''}`);
    expect(process.env['OSTREL_BIN']).toBeUndefined();
  });

  it('takes a contract of a stub and takes it again unchanged', async () => {
    const node = await startedNode();

    await node.push({ package: 'acme.orders.v1', descriptorSet: DESCRIPTOR_SET });
    await node.push({ package: 'acme.orders.v1', descriptorSet: DESCRIPTOR_SET });
  });

  it('refuses a contract that is not a descriptor set, naming the package', async () => {
    const node = await startedNode();

    await expect(
      node.push({ package: 'acme.orders.v1', descriptorSet: new Uint8Array([1, 2, 3]) }),
    ).rejects.toMatchObject({ name: 'ContractRefused', contract: 'acme.orders.v1' });
  });

  it('ends a call to an op whose contract was never pushed REJECTED, NOT_FOUND, not executed', async () => {
    const node = await startedNode();
    const orders = new OrdersClient(await clientOf(node));

    const result = await orders.create(request('o-1'));

    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.failure).toMatchObject({
        kind: 'ostrel',
        code: 'REJECTED',
        rejectReason: 'NOT_FOUND',
        executed: 'no',
        detail: 'unknown op',
      });
    }
  });

  it('ends a call to a pushed op with no responder NO_RESPONDERS, not executed', async () => {
    const node = await startedNode();
    await node.push({ package: 'acme.orders.v1', descriptorSet: DESCRIPTOR_SET });
    const orders = new OrdersClient(await clientOf(node));

    const result = await orders.create(request('o-1'));

    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.failure).toMatchObject({
        kind: 'ostrel',
        code: 'NO_RESPONDERS',
        executed: 'no',
      });
    }
  });

  it('throws the failure of a call that asked to throw', async () => {
    const node = await startedNode();
    await node.push({ package: 'acme.orders.v1', descriptorSet: DESCRIPTOR_SET });
    const orders = new OrdersClient(await clientOf(node));

    const error: unknown = await orders.create(request('o-1'), { throwOnError: true }).then(
      () => undefined,
      (thrown: unknown) => thrown,
    );

    expect(error).toBeInstanceOf(OstrelCallError);
    expect((error as OstrelCallError).failure).toMatchObject({ code: 'NO_RESPONDERS' });
  });

  it('refuses a request the contract cannot key before it is sent', async () => {
    const node = await startedNode();
    await node.push({ package: 'acme.orders.v1', descriptorSet: DESCRIPTOR_SET });
    const orders = new OrdersClient(await clientOf(node));

    const result = await orders.create(request(''));

    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.failure).toMatchObject({
        code: 'REJECTED',
        rejectReason: 'INVALID_ARGUMENT',
        executed: 'no',
        detail:
          'the sdk refused the request before sending it: the idempotency key field `order_id` ' +
          'of `acme.orders.v1.Orders/Create` is empty',
      });
    }
  });

  it('answers NOT_FOUND to the status of a call the node never saw', async () => {
    const node = await startedNode();
    const client = await clientOf(node);

    await expect(client.callStatus(UNKNOWN_CALL)).rejects.toMatchObject({
      name: 'RpcFailed',
      message: 'the gateway answered NOT_FOUND: unknown call',
    });
  });

  it('answers NOT_FOUND to the cancel of a call the node never saw', async () => {
    const node = await startedNode();
    const client = await clientOf(node);

    await expect(client.cancel(UNKNOWN_CALL, 'no longer needed')).rejects.toMatchObject({
      name: 'RpcFailed',
      message: 'the gateway answered NOT_FOUND: unknown call',
    });
  });

  it('lets in a client that names its id, with any secret', async () => {
    const node = await startedNode();
    const client = await clientOf(node, { clientId: 'billing-worker' });

    await expect(client.callStatus(UNKNOWN_CALL)).rejects.toMatchObject({
      name: 'RpcFailed',
      message: 'the gateway answered NOT_FOUND: unknown call',
    });
  });

  it('stops a node it started, and stopping again does nothing', async () => {
    const node = await OstrelNode.start();

    await node.stop();
    await node.stop();
    await expect(fetch(`${node.controlUrl}/api/v1/contracts`)).rejects.toThrow();
  });
});

describe('the test kit, from an image that does not exist', () => {
  const missing = `ostrel:no-such-image-${String(process.pid)}`;

  it('fails naming the image and starts no node from another source', async () => {
    const error: unknown = await OstrelNode.start({
      environment: { OSTREL_IMAGE: missing },
    }).then(
      () => undefined,
      (thrown: unknown) => thrown,
    );

    expect(error).toBeInstanceOf(NodeStartError);
    expect((error as NodeStartError).message).toContain(`OSTREL_IMAGE=${missing}`);
    expect((error as NodeStartError).message).toContain(missing);
  });

  it('does not fall back to the image when the binary it names is not there', async () => {
    const error: unknown = await OstrelNode.start({
      environment: { OSTREL_BIN: '/nonexistent/ostrel', OSTREL_IMAGE: missing },
    }).then(
      () => undefined,
      (thrown: unknown) => thrown,
    );

    expect(error).toBeInstanceOf(NodeStartError);
    expect((error as NodeStartError).message).toContain('OSTREL_BIN=/nonexistent/ostrel');
    expect((error as NodeStartError).message).not.toContain(missing);
  });

  it('refuses an image that is set and empty rather than choosing another', async () => {
    const error: unknown = await OstrelNode.start({ environment: { OSTREL_IMAGE: '' } }).then(
      () => undefined,
      (thrown: unknown) => thrown,
    );

    expect(error).toEqual(
      new NodeSourceError('`OSTREL_IMAGE` is set and empty; unset it or name what it takes'),
    );
  });
});
