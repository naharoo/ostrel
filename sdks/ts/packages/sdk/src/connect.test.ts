import { create, toBinary } from '@bufbuild/protobuf';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';

import { afterEach, describe, expect, it, vi } from 'vitest';

import { BoundsError } from './bounds.js';
import { connect } from './connect.js';
import { ConfigError, Endpoint, ClientId, ClientSecret, type Environment } from './config.js';
import { unaryOp } from './ops.js';
import { StreamBroken } from './outcome.js';
import { SDK_NAME, SDK_VERSION } from './runtime.js';
import { bounded } from './testing/bounded.js';
import { issueFor } from './testing/certificate.js';
import { neverSent } from './testing/failures.js';
import { accepted, completed } from './testing/frames.js';
import { ManualTime } from './testing/manual-time.js';
import { ScriptedPeer } from './testing/scripted-peer.js';
import { TokenError, type TokenSource } from './token.js';
import { CallStatusSchema, GetCallRequestSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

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

function environment(
  vars: Record<string, string> = {},
  files: Record<string, string> = {},
): Environment {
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
      connect(
        {},
        {
          environment: environment({
            ...SECRET,
            OSTREL_ENDPOINT: `http://127.0.0.1:${String(node.port)}`,
          }),
          tokenSource: source,
          time: new ManualTime().time(),
        },
      ),
    );
    const calling = ostrel.call(op, create(GetCallRequestSchema, { callId: 'x' }));
    const arrived = await bounded('the stream', node.nextStream());
    expect(arrived.headers.authorization).toBe('Bearer tok-a');
    expect(arrived.headers['ostrel-sdk']).toBe(`${SDK_NAME}/${SDK_VERSION}`);
    arrived.open();
    arrived.write(accepted());
    arrived.write(completed(toBinary(CallStatusSchema, create(CallStatusSchema, {}))));
    expect(await bounded('the call', calling)).toEqual({
      ok: true,
      value: create(CallStatusSchema, {}),
    });
  });

  it('is told before its first call whether the token endpoint takes its credentials', async () => {
    const node = await peer();
    const source = new Source();
    source.failure = TokenError.unreachable('down');
    await expect(
      connect(
        {},
        {
          environment: environment({
            ...SECRET,
            OSTREL_ENDPOINT: `http://127.0.0.1:${String(node.port)}`,
          }),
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

describe('a client connected over TLS', () => {
  it('trusts the authority its file holds, and no other', async () => {
    const issued = issueFor('127.0.0.1');
    const node = await ScriptedPeer.start({ tls: issued });
    cleanups.push(() => node.stop());
    const ostrel = await connect(
      {},
      {
        environment: environment(
          {
            ...SECRET,
            OSTREL_ENDPOINT: `https://127.0.0.1:${String(node.port)}`,
            OSTREL_TLS_CA_FILE: '/ca.pem',
          },
          { '/ca.pem': issued.certificate },
        ),
        tokenSource: new Source(),
        time: new ManualTime().time(),
      },
    );
    void ostrel.call(op, create(GetCallRequestSchema, {})).catch(() => undefined);
    const arrived = await bounded('the stream', node.nextStream());
    expect(arrived.headers.authorization).toBe('Bearer tok-a');
  });
});

describe('a client connected over TLS with no authority of its own', () => {
  it('trusts the system roots, which do not vouch for a certificate that vouches for itself, so nothing is sent', async () => {
    const issued = issueFor('127.0.0.1');
    const node = await ScriptedPeer.start({ tls: issued });
    cleanups.push(() => node.stop());
    const ostrel = await connect(
      {},
      {
        environment: environment({
          ...SECRET,
          OSTREL_ENDPOINT: `https://127.0.0.1:${String(node.port)}`,
        }),
        tokenSource: new Source(),
        time: new ManualTime().time(),
      },
    );
    const outcome = await bounded('the call', ostrel.call(op, create(GetCallRequestSchema, {})));
    expect(outcome).toEqual({
      ok: false,
      failure: neverSent(
        StreamBroken.neverWritten(
          `the node at 127.0.0.1:${String(node.port)} could not be reached`,
        ),
      ),
    });
    expect(node.streamsReceived).toBe(0);
  });
});

describe('a client connected from the process it runs in', () => {
  it('reads its environment and asks the token endpoint over the network', async () => {
    const node = await peer();
    const forms: string[] = [];
    const endpoint = createServer((request, response) => {
      const chunks: Buffer[] = [];
      request.on('data', (chunk: Buffer) => chunks.push(chunk));
      request.on('end', () => {
        forms.push(Buffer.concat(chunks).toString());
        response.setHeader('content-type', 'application/json');
        response.end(JSON.stringify({ access_token: 'tok-net', expires_in: 300 }));
      });
    });
    await new Promise<void>((resolve) => endpoint.listen(0, '127.0.0.1', resolve));
    cleanups.push(
      () =>
        new Promise<void>((resolve) => {
          endpoint.close(() => {
            resolve();
          });
        }),
    );
    const tokens = `http://127.0.0.1:${String((endpoint.address() as AddressInfo).port)}`;
    vi.stubEnv('OSTREL_ENDPOINT', `http://127.0.0.1:${String(node.port)}`);
    vi.stubEnv('OSTREL_TOKEN_ENDPOINT', tokens);
    for (const [key, value] of Object.entries(SECRET)) {
      vi.stubEnv(key, value);
    }
    try {
      const ostrel = await connect();
      void ostrel.call(op, create(GetCallRequestSchema, {})).catch(() => undefined);
      const arrived = await bounded('the stream', node.nextStream());
      expect(arrived.headers.authorization).toBe('Bearer tok-net');
      expect(forms).toEqual([
        'grant_type=client_credentials&client_id=billing&client_secret=s3cr3t',
      ]);
    } finally {
      vi.unstubAllEnvs();
    }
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
        {
          bounds: {
            connectMs: 0,
            attemptMs: 1,
            sessionOpenStartMs: 1,
            sessionOpenCapMs: 1,
            maxDecodingMessageBytes: 1,
          },
        },
        { environment: environment({ ...SECRET, OSTREL_ENDPOINT: 'http://127.0.0.1:1' }) },
      ),
    ).rejects.toThrow(BoundsError);
  });

  it('is refused where the certificate authority file is unreadable for no reason the system names', async () => {
    const throwing: Environment = {
      ...environment({
        ...SECRET,
        OSTREL_ENDPOINT: 'https://127.0.0.1:1',
        OSTREL_TLS_CA_FILE: '/ca.pem',
      }),
      readFile: () => {
        throw new Error('broken');
      },
    };
    await expect(connect({}, { environment: throwing, tokenSource: new Source() })).rejects.toThrow(
      new ConfigError('cannot read the certificate authority from `/ca.pem`: unreadable'),
    );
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
    ).rejects.toThrow(
      new ConfigError('cannot read the certificate authority from `/no/ca.pem`: ENOENT'),
    );
  });
});
