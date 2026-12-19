import { generateKeyPairSync } from 'node:crypto';
import { inspect } from 'node:util';

import { describe, expect, it } from 'vitest';

import { PrivateKey } from './assertion.js';
import { ClientId, ClientSecret, Endpoint, type Credentials } from './config.js';
import { ManualTime } from './testing/manual-time.js';
import {
  AccessToken,
  ClientTokens,
  TokenError,
  type EndpointAnswer,
  type TokenForm,
  type TokenSource,
} from './token.js';

const TOKEN_ENDPOINT = Endpoint.parse('https://ostrel.example/oauth2/token');
const BILLING = ClientId.parse('billing');

class FakeSource implements TokenSource {
  readonly asked: TokenForm[] = [];
  readonly read: string[] = [];
  readonly files = new Map<string, Uint8Array | Error>();
  answers: (EndpointAnswer | Error)[] = [];

  readFile(path: string): Promise<Uint8Array> {
    this.read.push(path);
    const file = this.files.get(path);
    if (file === undefined) {
      return Promise.reject(Object.assign(new Error('missing'), { code: 'ENOENT' }));
    }
    return file instanceof Error ? Promise.reject(file) : Promise.resolve(file);
  }

  ask(form: TokenForm): Promise<EndpointAnswer> {
    this.asked.push(form);
    const answer = this.answers.shift();
    if (answer === undefined) {
      throw new Error('the test scripted no answer');
    }
    return answer instanceof Error ? Promise.reject(answer) : Promise.resolve(answer);
  }
}

const issued = (token: string, expiresIn = 300): EndpointAnswer => ({
  status: 200,
  body: Buffer.from(JSON.stringify({ access_token: token, expires_in: expiresIn })),
});
const body = (value: unknown): EndpointAnswer => ({
  status: 200,
  body: Buffer.from(JSON.stringify(value)),
});
const secret: Credentials = {
  method: 'client_secret',
  clientId: BILLING,
  secret: ClientSecret.of('s3cr3t'),
};

function tokens(
  credentials: Credentials = secret,
  wallMs?: number,
): {
  tokens: ClientTokens;
  source: FakeSource;
  manual: ManualTime;
} {
  const source = new FakeSource();
  const manual = new ManualTime();
  if (wallMs !== undefined) {
    manual.setWall(wallMs);
  }
  return {
    tokens: new ClientTokens(credentials, TOKEN_ENDPOINT, source, manual.time()),
    source,
    manual,
  };
}

async function refusal(run: Promise<unknown>): Promise<TokenError> {
  return (await run.then(
    () => {
      throw new Error('a token was issued');
    },
    (error: unknown) => error,
  )) as TokenError;
}

describe('the token a client holds', () => {
  it('is fetched before the first RPC and held until its renewal point', async () => {
    const { tokens: held, source, manual } = tokens();
    source.answers.push(issued('first'));
    expect((await held.token()).expose()).toBe('first');
    manual.advance(199_999);
    expect((await held.token()).expose()).toBe('first');
    expect(source.asked).toHaveLength(1);
  });

  it('is renewed at exactly two thirds of its lifetime', async () => {
    const { tokens: held, source, manual } = tokens();
    source.answers.push(issued('first', 300), issued('second'));
    await held.token();
    manual.advance(200_000);
    expect((await held.token()).expose()).toBe('second');
    expect(source.asked).toHaveLength(2);
  });

  it('is renewed at two thirds of the lifetime the new token has', async () => {
    const { tokens: held, source, manual } = tokens();
    source.answers.push(issued('first', 300), issued('second', 30), issued('third'));
    await held.token();
    manual.advance(200_000);
    await held.token();
    manual.advance(19_999);
    expect((await held.token()).expose()).toBe('second');
    manual.advance(1);
    expect((await held.token()).expose()).toBe('third');
  });

  it('is renewed on demand, and the next ask fetches one', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(issued('first'), issued('second'));
    await held.token();
    held.renew();
    expect((await held.token()).expose()).toBe('second');
  });

  it('is fetched once for callers that ask together', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(issued('only'));
    const asked = await Promise.all([held.token(), held.token(), held.token()]);
    expect(asked.map((token) => token.expose())).toEqual(['only', 'only', 'only']);
    expect(source.asked).toHaveLength(1);
  });

  it('is not held when the fetch failed, so the next ask fetches again', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(
      new TokenError('endpoint_unreachable', 'the token endpoint cannot be reached: down'),
      issued('later'),
    );
    await refusal(held.token());
    expect((await held.token()).expose()).toBe('later');
  });

  it('is fetched anew when a renewal was asked for while a fetch was in flight', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(issued('stale'), issued('fresh'));
    const first = held.token();
    held.renew();
    const second = held.token();
    expect((await first).expose()).toBe('stale');
    expect((await second).expose()).toBe('fresh');
  });

  it('never prints itself', () => {
    const token = new AccessToken('abc.def');
    for (const printed of [String(token), JSON.stringify(token), inspect(token)]) {
      expect(printed).not.toContain('abc.def');
    }
    expect(String(token)).toBe('AccessToken(<redacted>)');
  });
});

describe('the answer of the token endpoint', () => {
  it('requires expires_in', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(body({ access_token: 't' }));
    expect(await refusal(held.token())).toEqual(
      new TokenError(
        'malformed',
        "the token endpoint's answer is no token response: it says nothing about how long its token lives, so the sdk cannot renew it",
      ),
    );
  });

  it('refuses a token that lives no time', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(issued('t', 0));
    expect((await refusal(held.token())).message).toBe(
      "the token endpoint's answer is no token response: its access token lives for no time at all",
    );
  });

  it.each([
    ['-1', -1],
    ['a fraction', 1.5],
    ['text', '300'],
    ['null', null],
  ])('refuses an expires_in that is %s as unreadable', async (_name, value) => {
    const { tokens: held, source } = tokens();
    source.answers.push(body({ access_token: 't', expires_in: value }));
    expect((await refusal(held.token())).message).toBe(
      "the token endpoint's answer is no token response: it cannot be read as one",
    );
  });

  it('refuses a body that is not JSON as unreadable', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push({ status: 200, body: Buffer.from('<html>') });
    expect((await refusal(held.token())).message).toBe(
      "the token endpoint's answer is no token response: it cannot be read as one",
    );
  });

  it.each([[[1]], ['text'], [null]])('refuses a body that is %j as unreadable', async (value) => {
    const { tokens: held, source } = tokens();
    source.answers.push(body(value));
    expect((await refusal(held.token())).message).toContain('it cannot be read as one');
  });

  it('refuses an answer that names no access token', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(body({ expires_in: 300 }));
    expect((await refusal(held.token())).message).toBe(
      "the token endpoint's answer is no token response: it names no access token",
    );
  });

  it('refuses an access token that is no text as unreadable', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(body({ access_token: 7, expires_in: 300 }));
    expect((await refusal(held.token())).message).toContain('it cannot be read as one');
  });

  it('refuses an empty access token', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(body({ access_token: '', expires_in: 300 }));
    expect((await refusal(held.token())).message).toBe(
      "the token endpoint's answer is no token response: its access token is empty",
    );
  });

  it('never quotes the answer in what it refuses', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(body({ access_token: 'leaky-token', expires_in: 'x' }));
    expect((await refusal(held.token())).message).not.toContain('leaky-token');
  });

  it.each([400, 401])(
    'reports a %i with an RFC 6749 error as a refusal with its description',
    async (status) => {
      const { tokens: held, source } = tokens();
      source.answers.push({
        status,
        body: Buffer.from(
          JSON.stringify({ error: 'invalid_client', error_description: 'bad secret' }),
        ),
      });
      const error = await refusal(held.token());
      expect(error).toEqual(
        new TokenError(
          'refused',
          "the token endpoint refused the client's credentials: invalid_client: bad secret",
        ),
      );
      expect(error.isTransient).toBe(false);
    },
  );

  it('reports a refusal without a description by its error alone', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push({
      status: 400,
      body: Buffer.from('{"error":"invalid_request","error_description":""}'),
    });
    expect((await refusal(held.token())).message).toBe(
      "the token endpoint refused the client's credentials: invalid_request",
    );
  });

  it('reports a 401 that is no RFC 6749 error as an unexpected status', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push({ status: 401, body: Buffer.from('nope') });
    const error = await refusal(held.token());
    expect(error).toEqual(
      new TokenError(
        'unexpected_status',
        'the token endpoint answered 401, which is no token response',
      ),
    );
    expect(error.isTransient).toBe(false);
  });

  it('reports a body that has no error as an unexpected status', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push({ status: 400, body: Buffer.from('{}') });
    expect((await refusal(held.token())).message).toBe(
      'the token endpoint answered 400, which is no token response',
    );
  });

  it.each([
    [499, false],
    [500, true],
    [503, true],
  ])('reports a %i as unexpected, transient only from 500', async (status, transient) => {
    const { tokens: held, source } = tokens();
    source.answers.push({ status, body: Buffer.alloc(0) });
    const error = await refusal(held.token());
    expect(error.message).toBe(
      `the token endpoint answered ${String(status)}, which is no token response`,
    );
    expect(error.isTransient).toBe(transient);
  });

  it('reports a 201 as an unexpected status', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push({ status: 201, body: Buffer.from('{"access_token":"t","expires_in":9}') });
    expect((await refusal(held.token())).message).toBe(
      'the token endpoint answered 201, which is no token response',
    );
  });

  it('keeps an endpoint that could not be reached as transient', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(TokenError.unreachable('connection refused'));
    const error = await refusal(held.token());
    expect(error).toEqual(
      new TokenError(
        'endpoint_unreachable',
        'the token endpoint cannot be reached: connection refused',
      ),
    );
    expect(error.isTransient).toBe(true);
  });

  it.each(['malformed', 'refused', 'assertion_empty', 'unexpected_status'] as const)(
    'is not transient when it is %s',
    (kind) => {
      expect(new TokenError(kind, 'x').isTransient).toBe(false);
    },
  );
});

describe('the grant of a client', () => {
  it('with a secret is the client credentials grant with the client id and the secret', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(issued('t'));
    await held.token();
    expect(source.asked[0]?.fields).toEqual([
      ['grant_type', 'client_credentials'],
      ['client_id', 'billing'],
      ['client_secret', 's3cr3t'],
    ]);
  });

  it('prints only the names of its fields', async () => {
    const { tokens: held, source } = tokens();
    source.answers.push(issued('t'));
    await held.token();
    const printed = String(source.asked[0]);
    expect(printed).toBe('TokenForm(grant_type, client_id, client_secret)');
    expect(JSON.stringify(source.asked[0])).not.toContain('s3cr3t');
    expect(inspect(source.asked[0])).toBe(printed);
  });

  it('of a federated client reads its assertion at every request, trimmed', async () => {
    const federated: Credentials = {
      method: 'federation',
      assertionFile: '/secrets/token',
      clientId: undefined,
    };
    const { tokens: held, source, manual } = tokens(federated);
    source.files.set('/secrets/token', Buffer.from('  first.jwt\n'));
    source.answers.push(issued('a'), issued('b'));
    await held.token();
    source.files.set('/secrets/token', Buffer.from('second.jwt'));
    manual.advance(200_000);
    await held.token();
    expect(source.read).toEqual(['/secrets/token', '/secrets/token']);
    expect(source.asked.map((form) => form.fields)).toEqual([
      [
        ['grant_type', 'client_credentials'],
        ['client_assertion_type', 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer'],
        ['client_assertion', 'first.jwt'],
      ],
      [
        ['grant_type', 'client_credentials'],
        ['client_assertion_type', 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer'],
        ['client_assertion', 'second.jwt'],
      ],
    ]);
  });

  it('of a federated client names the client when it has an id', async () => {
    const federated: Credentials = {
      method: 'federation',
      assertionFile: '/secrets/token',
      clientId: BILLING,
    };
    const { tokens: held, source } = tokens(federated);
    source.files.set('/secrets/token', Buffer.from('x'));
    source.answers.push(issued('a'));
    await held.token();
    expect(source.asked[0]?.fields.at(-1)).toEqual(['client_id', 'billing']);
  });

  it('of a federated client is refused when the assertion cannot be read', async () => {
    const federated: Credentials = {
      method: 'federation',
      assertionFile: '/secrets/token',
      clientId: undefined,
    };
    const { tokens: held } = tokens(federated);
    const error = await refusal(held.token());
    expect(error).toEqual(
      new TokenError(
        'assertion_unreadable',
        'cannot read the client assertion from `/secrets/token`: ENOENT',
      ),
    );
    expect(error.isTransient).toBe(false);
  });

  it('of a federated client is refused when the assertion is no text', async () => {
    const federated: Credentials = {
      method: 'federation',
      assertionFile: '/secrets/token',
      clientId: undefined,
    };
    const { tokens: held, source } = tokens(federated);
    source.files.set('/secrets/token', Buffer.from([0xff, 0xfe]));
    expect((await refusal(held.token())).message).toBe(
      'the client assertion in `/secrets/token` is not text',
    );
  });

  it.each(['', '  \n'])(
    'of a federated client is refused when the assertion is %j',
    async (text) => {
      const federated: Credentials = {
        method: 'federation',
        assertionFile: '/secrets/token',
        clientId: undefined,
      };
      const { tokens: held, source } = tokens(federated);
      source.files.set('/secrets/token', Buffer.from(text));
      expect((await refusal(held.token())).message).toBe(
        'the client assertion in `/secrets/token` is empty',
      );
    },
  );

  it('of a private key client is a new assertion for every request, naming the token endpoint', async () => {
    const jwk = JSON.stringify(generateKeyPairSync('ed25519').privateKey.export({ format: 'jwk' }));
    const keyed: Credentials = {
      method: 'private_key_jwt',
      clientId: BILLING,
      key: PrivateKey.fromJwk(jwk),
    };
    const { tokens: held, source, manual } = tokens(keyed, 1_800_000_000_000);
    source.answers.push(issued('a'), issued('b'));
    await held.token();
    manual.advance(200_000);
    await held.token();
    const claims = source.asked.map((form) => {
      const assertion = form.fields.find(([name]) => name === 'client_assertion')?.[1] ?? '';
      return JSON.parse(
        Buffer.from(assertion.split('.')[1] ?? '', 'base64url').toString(),
      ) as Record<string, unknown>;
    });
    expect(claims.map((c) => c['aud'])).toEqual([TOKEN_ENDPOINT.href, TOKEN_ENDPOINT.href]);
    expect(claims.map((c) => c['exp'])).toEqual([1_800_000_060, 1_800_000_260]);
    expect(claims[0]?.['jti']).not.toBe(claims[1]?.['jti']);
    expect(source.asked[0]?.fields.map(([name]) => name)).toEqual([
      'grant_type',
      'client_assertion_type',
      'client_assertion',
      'client_id',
    ]);
    expect(source.asked[0]?.fields.at(-1)).toEqual(['client_id', 'billing']);
  });

  it('keeps the wall it read when it started, so a step of the wall clock cannot move a renewal', async () => {
    const { tokens: held, source, manual } = tokens();
    source.answers.push(issued('a'), issued('b'));
    await held.token();
    manual.setWall(0);
    manual.advance(199_999);
    expect((await held.token()).expose()).toBe('a');
    expect(source.asked).toHaveLength(1);
  });
});
