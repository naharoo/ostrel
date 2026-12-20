import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterEach, describe, expect, it } from 'vitest';

import { Endpoint } from './config.js';
import { bounded } from './testing/bounded.js';
import { issueFor } from './testing/certificate.js';
import { ManualTime } from './testing/manual-time.js';
import { httpTokenSource } from './token-source.js';
import { TokenError, TokenForm } from './token.js';
import { waits } from './time.js';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

interface Received {
  readonly method: string | undefined;
  readonly url: string | undefined;
  readonly contentType: string | undefined;
  readonly body: string;
}

async function listen(server: http.Server | https.Server): Promise<number> {
  await new Promise<void>((resolve) => {
    server.listen(0, '127.0.0.1', resolve);
  });
  cleanups.push(
    () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => {
          resolve();
        });
      }),
  );
  return (server.address() as AddressInfo).port;
}

function answering(status: number, body: string, received: Received[]): http.RequestListener {
  return (request, response) => {
    const chunks: Buffer[] = [];
    request.on('data', (chunk: Buffer) => chunks.push(chunk));
    request.on('end', () => {
      received.push({
        method: request.method,
        url: request.url,
        contentType: request.headers['content-type'],
        body: Buffer.concat(chunks).toString('utf8'),
      });
      response.writeHead(status, { 'content-type': 'application/json' });
      response.end(body);
    });
  };
}

const FORM = new TokenForm([
  ['grant_type', 'client_credentials'],
  ['client_id', 'billing'],
  ['client_secret', 'a b&c=d'],
]);

function sourceFor(
  url: string,
  authority?: string,
  manual = new ManualTime(),
): ReturnType<typeof httpTokenSource> {
  return httpTokenSource(Endpoint.parse(url), authority, manual.time());
}

describe('the token request over HTTP', () => {
  it('posts the form url-encoded in the order of its fields and answers the status and the body', async () => {
    const received: Received[] = [];
    const port = await listen(
      http.createServer(answering(200, '{"access_token":"t","expires_in":60}', received)),
    );
    const answer = await bounded(
      'the answer',
      sourceFor(`http://127.0.0.1:${String(port)}/oauth2/token`).ask(
        FORM,
        new AbortController().signal,
      ),
    );
    expect(answer.status).toBe(200);
    expect(new TextDecoder().decode(answer.body)).toBe('{"access_token":"t","expires_in":60}');
    expect(received).toEqual([
      {
        method: 'POST',
        url: '/oauth2/token',
        contentType: 'application/x-www-form-urlencoded',
        body: 'grant_type=client_credentials&client_id=billing&client_secret=a%20b%26c%3Dd',
      },
    ]);
  });

  it('answers the status of a refusal as well, which is for the token rules to read', async () => {
    const port = await listen(http.createServer(answering(401, '{"error":"invalid_client"}', [])));
    const answer = await bounded(
      'the answer',
      sourceFor(`http://127.0.0.1:${String(port)}/oauth2/token`).ask(
        FORM,
        new AbortController().signal,
      ),
    );
    expect(answer.status).toBe(401);
  });

  it('is unreachable where nothing listens', async () => {
    const unused = http.createServer();
    const free = await listen(unused);
    await new Promise<void>((resolve) => {
      unused.close(() => {
        resolve();
      });
    });
    const failure = await bounded(
      'the failure',
      sourceFor(`http://127.0.0.1:${String(free)}/oauth2/token`)
        .ask(FORM, new AbortController().signal)
        .catch((error: unknown) => error),
    );
    expect(failure).toBeInstanceOf(TokenError);
    expect((failure as TokenError).kind).toBe('endpoint_unreachable');
    expect((failure as TokenError).message).toMatch(/^the token endpoint cannot be reached: /);
  });

  it('is unreachable once its bound passed, and the bound is counted on the time the client reads', async () => {
    const port = await listen(http.createServer(() => undefined));
    const manual = new ManualTime();
    const asking = sourceFor(`http://127.0.0.1:${String(port)}/oauth2/token`, undefined, manual)
      .ask(FORM, new AbortController().signal)
      .catch((error: unknown) => error);
    await bounded('the bound to be asleep', manual.untilDue(waits.tokenRequest, [10_000]));
    manual.advance(9_999);
    expect(manual.asleep(waits.tokenRequest)).toBe(1);
    manual.advance(1);
    expect(await bounded('the failure', asking)).toEqual(
      TokenError.unreachable('the request was not answered in time'),
    );
  });

  it('puts the bound out once the answer came', async () => {
    const port = await listen(http.createServer(answering(200, '{}', [])));
    const manual = new ManualTime();
    await bounded(
      'the answer',
      sourceFor(`http://127.0.0.1:${String(port)}/oauth2/token`, undefined, manual).ask(
        FORM,
        new AbortController().signal,
      ),
    );
    expect(manual.asleep(waits.tokenRequest)).toBe(0);
  });
});

describe('the token request over TLS', () => {
  const issued = issueFor('127.0.0.1');

  async function secure(): Promise<number> {
    return listen(
      https.createServer(
        { key: issued.key, cert: issued.certificate },
        answering(200, '{"ok":true}', []),
      ),
    );
  }

  function authorityFile(pem: string): string {
    const directory = mkdtempSync(join(tmpdir(), 'ostrel-ts-ca-'));
    cleanups.push(() => {
      rmSync(directory, { recursive: true, force: true });
    });
    const path = join(directory, 'ca.pem');
    writeFileSync(path, pem);
    return path;
  }

  it('trusts the endpoint the authority file vouches for, which replaces the system roots', async () => {
    const port = await secure();
    const answer = await bounded(
      'the answer',
      sourceFor(
        `https://127.0.0.1:${String(port)}/oauth2/token`,
        authorityFile(issued.certificate),
      ).ask(FORM, new AbortController().signal),
    );
    expect(answer.status).toBe(200);
  });

  it('is unreachable where the authority does not vouch for the endpoint', async () => {
    const port = await secure();
    const failure = await bounded(
      'the failure',
      sourceFor(
        `https://127.0.0.1:${String(port)}/oauth2/token`,
        authorityFile(issueFor('127.0.0.1').certificate),
      )
        .ask(FORM, new AbortController().signal)
        .catch((error: unknown) => error),
    );
    expect((failure as TokenError).kind).toBe('endpoint_unreachable');
  });

  it('is unreachable where the system roots do not vouch for it', async () => {
    const port = await secure();
    const failure = await bounded(
      'the failure',
      sourceFor(`https://127.0.0.1:${String(port)}/oauth2/token`)
        .ask(FORM, new AbortController().signal)
        .catch((error: unknown) => error),
    );
    expect((failure as TokenError).kind).toBe('endpoint_unreachable');
  });

  it('is unreachable where the authority file cannot be read', async () => {
    const port = await secure();
    const failure = await bounded(
      'the failure',
      sourceFor(
        `https://127.0.0.1:${String(port)}/oauth2/token`,
        join(tmpdir(), 'ostrel-ts-no-such-authority.pem'),
      )
        .ask(FORM, new AbortController().signal)
        .catch((error: unknown) => error),
    );
    expect((failure as TokenError).kind).toBe('endpoint_unreachable');
  });
});

describe('the file of an assertion', () => {
  it('is read as the bytes it holds', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'ostrel-ts-assertion-'));
    cleanups.push(() => {
      rmSync(directory, { recursive: true, force: true });
    });
    const path = join(directory, 'token');
    writeFileSync(path, 'header.body.signature\n');
    const bytes = await sourceFor('http://127.0.0.1:1/oauth2/token').readFile(path);
    expect(new TextDecoder().decode(bytes)).toBe('header.body.signature\n');
  });

  it('is not read where it is not there', async () => {
    const failure = await sourceFor('http://127.0.0.1:1/oauth2/token')
      .readFile(join(tmpdir(), 'ostrel-ts-no-such-file'))
      .catch((error: unknown) => error);
    expect((failure as NodeJS.ErrnoException).code).toBe('ENOENT');
  });
});
