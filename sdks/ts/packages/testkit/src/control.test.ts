import { createServer, type IncomingMessage, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

import { afterEach, describe, expect, it } from 'vitest';

import { ContractRefused, pushContract } from './control.js';

const servers: Server[] = [];
afterEach(async () => {
  for (const server of servers.splice(0)) {
    await new Promise((resolve) => server.close(resolve));
  }
});

async function control(
  answer: (request: IncomingMessage, body: string) => { status: number; body: string },
): Promise<{ url: string; seen: { path: string; method: string; body: string; token: string }[] }> {
  const seen: { path: string; method: string; body: string; token: string }[] = [];
  const server = createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on('data', (chunk: Buffer) => chunks.push(chunk));
    request.on('end', () => {
      const body = Buffer.concat(chunks).toString('utf8');
      seen.push({
        path: request.url ?? '',
        method: request.method ?? '',
        body,
        token: request.headers.authorization ?? '',
      });
      const { status, body: reply } = answer(request, body);
      response.statusCode = status;
      response.setHeader('content-type', 'application/json');
      response.end(reply);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  servers.push(server);
  return { url: `http://127.0.0.1:${String((server.address() as AddressInfo).port)}`, seen };
}

describe('a contract pushed through the control port', () => {
  it('is the package and its descriptor set in base64, as a dev node admits it', async () => {
    const node = await control(() => ({ status: 200, body: '{"ok":true,"revision":1}' }));
    await pushContract(node.url, {
      package: 'acme.orders.v1',
      descriptorSet: Uint8Array.of(1, 2, 3),
    });
    expect(node.seen).toEqual([
      {
        path: '/api/v1/contracts:push',
        method: 'POST',
        body: JSON.stringify({ package: 'acme.orders.v1', descriptor_set: 'AQID', force: false }),
        token: 'Bearer dev',
      },
    ]);
  });

  it('takes a descriptor set that is already base64 as it is', async () => {
    const node = await control(() => ({ status: 200, body: '{"ok":true}' }));
    await pushContract(node.url, { package: 'acme.orders.v1', descriptorSet: 'AQID' });
    expect(JSON.parse(node.seen[0]?.body ?? '{}')).toEqual({
      package: 'acme.orders.v1',
      descriptor_set: 'AQID',
      force: false,
    });
  });

  it('is refused, with what the node said, where the node does not take it', async () => {
    const node = await control(() => ({
      status: 422,
      body: '{"ok":false,"errors":[{"path":"acme.orders.v1","code":"X","message":"no"}]}',
    }));
    await expect(
      pushContract(node.url, { package: 'acme.orders.v1', descriptorSet: 'AQID' }),
    ).rejects.toThrow(
      new ContractRefused(
        'acme.orders.v1',
        422,
        '{"ok":false,"errors":[{"path":"acme.orders.v1","code":"X","message":"no"}]}',
      ),
    );
  });

  it('says so in words that name the package and the status', () => {
    expect(new ContractRefused('acme.orders.v1', 409, 'conflict').message).toBe(
      'the node refused the contract `acme.orders.v1` with status 409: conflict',
    );
  });
});
