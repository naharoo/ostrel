import { create, toBinary } from '@bufbuild/protobuf';
import { afterEach, describe, expect, it } from 'vitest';

import { BoundsError } from './bounds.js';
import { connect } from './connect.js';
import { ConfigError, Endpoint, ClientId, ClientSecret, type Environment } from './config.js';
import { unaryOp } from './ops.js';
import { SDK_NAME } from './index.js';
import { SDK_VERSION } from './runtime.js';
import { bounded } from './testing/bounded.js';
import { accepted, completed } from './testing/frames.js';
import { ManualTime } from './testing/manual-time.js';
import { ScriptedPeer } from './testing/scripted-peer.js';
import { TokenError, type TokenSource } from './token.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

class Source implements TokenSource {
  asked = 0;
  failure: Error | undefined;

  readFile(): Promise<Uint8Array> {
    return Promise.reject(new Error('no file'));
  }

  ask(): Promise<{ status: number; body: Uint8Array }> {
    this.asked += 1;
    return this.failure === undefined
      ? Promise.resolve({
          status: 200,
          body: Buffer.from(JSON.stringify({ access_token: 'tok-a', expires_in: 300 })),
        })
      : Promise.reject(this.failure);
  }
}

function environment(vars: Record<string, string> = {}, files: Record<string, string> = {}): Environment {
  return {
    var: (key) => vars[key],
    fileExists: (path) => path in files,
    readFile(path) {
      const contents = files[path];
      if (contents === undefined) {
        throw Object.assign(new Error('no such file'), { code: 'ENOENT' });
      }
      return contents;
    },
  };
}

const SECRET = {
  OSTREL_AUTH: 'client_secret',
  OSTREL_CLIENT_ID: 'billing',
  OSTREL_CLIENT_SECRET: 's3cr3t',
};

async function peer(): Promise<ScriptedPeer> {
  const started = await ScriptedPeer.start();
  cleanups.push(() => started.stop());
  return started;
}

const op = unaryOp({
  id: 'acme.orders.v1.Orders/Create',
  contentHash: 'sha256:abc',
  requestType: 'ostrel.gateway.v1.GetCallRequest',
  request: GetCallRequestSchema,
  response: CallStatusSchema,
  errors: { decode: () => undefined, encode: (error: never) => error },
});

describe('a client that is connected', () => {
  it('calls the gateway it was given, as the client it was given, naming this sdk', async () => {
    const node = await peer();
    const source = new Source();
    const ostrel = await bounded(
      'the connection',
      connect({}, {
        environment: environment({ ...SECRET, OSTREL_ENDPOINT: `http://127.0.0.1:${String(node.port)}` }),
        tokenSource: source,
        time: new ManualTime().time(),
      }),
    );
    const calling = ostrel.call(op, create(GetCallRequestSchema, { callId: 'x' }));
    const arrived = await bounded('the stream', node.nextStream());
    expect(arrived.headers.authorization).toBe('Bearer tok-a');
    expect(arrived.headers['ostrel-sdk']).toBe(`${SDK_NAME}/${SDK_VERSION}`);
    arrived.open();
    arrived.write(accepted());
    arrived.write(completed(toBinary(CallStatusSchema, create(CallStatusSchema, {}))));
    expect(await bounded('the call', calling)).toMatchObject({ ok: false });
  });

  it('is told before its first call whether the token endpoint takes its credentials', async () => {
    const node = await peer();
    const source = new Source();
    source.failure = TokenError.unreachable('down');
    await expect(
      connect(
        {},
        {
          environment: environment({ ...SECRET, OSTREL_ENDPOINT: `http://127.0.0.1:${String(node.port)}` }),
          tokenSource: source,
          time: new ManualTime().time(),
        },
      ),
    ).rejects.toThrow(TokenError.unreachable('down'));
    expect(node.sessionsOpened).toBe(0);
  });

  it('takes what the settings give over what the environment says', async () => {
    const node = await peer();
    const ostrel = await connect(
      {
        endpoint: Endpoint.parse(`http://127.0.0.1:${String(node.port)}`),
        auth: 'client_secret',
        clientId: ClientId.parse('billing'),
        clientSecret: ClientSecret.of('s3cr3t'),
      },
      { environment: environment(), tokenSource: new Source(), time: new ManualTime().time() },
    );
    expect(ostrel).toBeDefined();
  });
});

describe('a client that cannot be configured', () => {
  it('is refused with no endpoint', async () => {
    await expect(connect({}, { environment: environment(SECRET) })).rejects.toThrow(
      new ConfigError('`OSTREL_ENDPOINT` is required and names the gateway a caller reaches'),
    );
  });

  it('is refused with bounds that are nothing', async () => {
    await expect(
      connect(
        { bounds: { connectMs: 0, attemptMs: 1, sessionOpenStartMs: 1, sessionOpenCapMs: 1, maxDecodingMessageBytes: 1 } },
        { environment: environment({ ...SECRET, OSTREL_ENDPOINT: 'http://127.0.0.1:1' }) },
      ),
    ).rejects.toThrow(BoundsError);
  });

  it('is refused where the certificate authority file cannot be read', async () => {
    await expect(
      connect(
        {},
        {
          environment: environment({
            ...SECRET,
            OSTREL_ENDPOINT: 'https://127.0.0.1:1',
            OSTREL_TLS_CA_FILE: '/no/ca.pem',
          }),
          tokenSource: new Source(),
        },
      ),
    ).rejects.toThrow(new ConfigError('cannot read the certificate authority from `/no/ca.pem`: ENOENT'));
  });
});
