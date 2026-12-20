import { afterEach, describe, expect, it } from 'vitest';

import type { Environment } from './config.js';
import * as raw from './raw.js';
import { SDK_NAME, SDK_VERSION } from './runtime.js';
import { bounded } from './testing/bounded.js';
import { accepted, completed, decodeOf } from './testing/frames.js';
import { ManualTime } from './testing/manual-time.js';
import { ScriptedPeer } from './testing/scripted-peer.js';
import { waits } from './time.js';
import type { TokenSource } from './token.js';
import { InvokeClientFrameSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

const tokens: TokenSource = {
  readFile: () => Promise.reject(new Error('no file')),
  ask: () =>
    Promise.resolve({
      status: 200,
      body: Buffer.from(JSON.stringify({ access_token: 'tok-a', expires_in: 300 })),
    }),
};

function environment(port: number): Environment {
  const vars: Record<string, string> = {
    OSTREL_ENDPOINT: `http://127.0.0.1:${String(port)}`,
    OSTREL_AUTH: 'client_secret',
    OSTREL_CLIENT_ID: 'billing',
    OSTREL_CLIENT_SECRET: 's3cr3t',
  };
  return {
    var: (key) => vars[key],
    fileExists: () => false,
    readFile: () => {
      throw new Error('no file');
    },
  };
}

async function peer(): Promise<ScriptedPeer> {
  const started = await ScriptedPeer.start();
  cleanups.push(() => started.stop());
  return started;
}

describe('the raw surface of the runtime', () => {
  it('is the raw client, its argument error, the time seam and the jitter the driver of a port fills', () => {
    expect(Object.keys(raw).sort()).toEqual(
      [
        'RawArgumentError',
        'RawCallHandle',
        'RawBroadcast',
        'RawClient',
        'RawItems',
        'RawResponse',
        'RawSender',
        'RawStreams',
        'ReconnectBackoff',
        'SDK_NAME',
        'SDK_VERSION',
        'Time',
        'Wait',
        'connectRaw',
        'rawHandlers',
        'traceReport',
        'waits',
      ].sort(),
    );
  });

  it('is connected like a client, naming this sdk, and calls the gateway with the payload it is given', async () => {
    const node = await peer();
    const client = await bounded(
      'the connection',
      raw.connectRaw(
        {},
        {
          environment: environment(node.port),
          tokenSource: tokens,
          time: new ManualTime().time(),
        },
      ),
    );
    const starting = client.start({
      op: 'acme.orders.v1.Orders/Create',
      payload: Uint8Array.of(104),
    });
    const arrived = await bounded('the stream', node.nextStream());
    expect(arrived.headers['ostrel-sdk']).toBe(`${SDK_NAME}/${SDK_VERSION}`);
    arrived.open();
    arrived.write(accepted());
    arrived.write(completed(Uint8Array.of(111)));
    const started = await bounded('the start', starting);
    if (!started.ok) {
      throw new Error('the call did not start');
    }
    expect(await bounded('the result', started.handle.result())).toEqual({
      kind: 'response',
      payload: Uint8Array.of(111),
    });
    const frame = decodeOf(
      InvokeClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    if (frame.frame.case !== 'header') {
      throw new Error('the first frame of an Invoke is no header');
    }
    expect(Array.from(frame.frame.value.payload ?? [])).toEqual([104]);
  });

  it('draws the wait before a keyed call is submitted again from the back-off it is given', async () => {
    const node = await peer();
    const manual = new ManualTime();
    const draws: number[] = [];
    const client = await bounded(
      'the connection',
      raw.connectRaw(
        {},
        {
          environment: environment(node.port),
          tokenSource: tokens,
          time: manual.time(),
          backoff: new raw.ReconnectBackoff((window) => {
            draws.push(window);
            return 7;
          }),
        },
      ),
    );
    const starting = client.start({
      op: 'acme.orders.v1.Orders/Create',
      dedup: 'generated',
    });
    const first = await bounded('the first stream', node.nextStream());
    first.open();
    first.finish(0);
    await bounded('the back-off', manual.untilDue(waits.resubmissionBackoff, [7]));
    expect(draws).toEqual([100]);
    manual.advance(7);
    const second = await bounded('the second stream', node.nextStream());
    second.open();
    second.write(accepted());
    second.write(completed(Uint8Array.of(1)));
    expect(await bounded('the start', starting)).toEqual({
      ok: true,
      handle: expect.any(raw.RawCallHandle) as raw.RawCallHandle,
    });
  });
});
