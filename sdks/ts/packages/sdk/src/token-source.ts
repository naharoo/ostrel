import { readFile } from 'node:fs/promises';
import http from 'node:http';
import https from 'node:https';

import type { Endpoint } from './config.js';
import { Elapsed, waits, type Time } from './time.js';
import { TokenError, type EndpointAnswer, type TokenForm, type TokenSource } from './token.js';

/** How long one request to the token endpoint may take, so that an endpoint that never answers ends as unreachable. */
export const TOKEN_REQUEST_MS = 10_000;

function encode(form: TokenForm): string {
  return form.fields
    .map(([name, value]) => `${encodeURIComponent(name)}=${encodeURIComponent(value)}`)
    .join('&');
}

async function post(
  endpoint: Endpoint,
  authority: string | undefined,
  form: TokenForm,
  signal: AbortSignal,
): Promise<EndpointAnswer> {
  const ca = authority === undefined ? undefined : await readFile(authority);
  const body = encode(form);
  return new Promise((resolve, reject) => {
    const options = {
      method: 'POST',
      signal,
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        'content-length': Buffer.byteLength(body),
      },
      ...(ca === undefined ? {} : { ca }),
    };
    const request = (endpoint.isTls ? https : http).request(endpoint.href, options, (response) => {
      const chunks: Buffer[] = [];
      response.on('data', (chunk: Buffer) => chunks.push(chunk));
      response.on('error', reject);
      response.on('end', () => {
        resolve({ status: response.statusCode ?? 0, body: Buffer.concat(chunks) });
      });
    });
    request.on('error', reject);
    request.end(body);
  });
}

/**
 * Where the access tokens of a client come from over the network: one HTTP request per grant, to the token endpoint,
 * which is verified against the authority file when one is named and against the system roots otherwise.
 */
export function httpTokenSource(
  endpoint: Endpoint,
  authority: string | undefined,
  time: Time,
): TokenSource {
  return {
    readFile: (path) => readFile(path),
    async ask(form, signal) {
      try {
        return await time.timeout(waits.tokenRequest, TOKEN_REQUEST_MS, (bound) =>
          post(endpoint, authority, form, AbortSignal.any([signal, bound])),
        );
      } catch (error) {
        throw TokenError.unreachable(
          error instanceof Elapsed
            ? 'the request was not answered in time'
            : (error as Error).message,
        );
      }
    },
  };
}
