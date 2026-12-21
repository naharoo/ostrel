/** The command line both fixtures agree on, read without a dependency. */
import { EXCHANGES, type Exchange } from './script.js';

const ENDPOINT = '--endpoint';
const CLIENT_ID = '--client-id';
const CREDENTIAL = '--secret';
const GROUP = '--group';
const EXCHANGE = '--exchange';

/** What a fixture was given that it cannot serve or call with. */
export class UnusableArgumentsError extends Error {
  override readonly name = 'UnusableArgumentsError';
}

export interface ResponderArguments {
  readonly endpoint: string;
  readonly clientId: string;
  readonly secret: string;
  readonly group: string;
}

export interface CallerArguments {
  readonly endpoint: string;
  readonly clientId: string;
  readonly secret: string;
  readonly exchange: Exchange;
}

export function parseResponder(given: readonly string[]): ResponderArguments {
  const read = named(given, [ENDPOINT, CLIENT_ID, CREDENTIAL, GROUP]);
  return {
    endpoint: read.get(ENDPOINT) ?? '',
    clientId: read.get(CLIENT_ID) ?? '',
    secret: read.get(CREDENTIAL) ?? '',
    group: read.get(GROUP) ?? '',
  };
}

export function parseCaller(given: readonly string[]): CallerArguments {
  const read = named(given, [ENDPOINT, CLIENT_ID, CREDENTIAL, EXCHANGE]);
  const exchange = read.get(EXCHANGE) ?? '';
  const known = EXCHANGES.find((candidate) => candidate === exchange);
  if (known === undefined) {
    throw new UnusableArgumentsError(`\`${exchange}\` is no exchange of the matrix`);
  }
  return {
    endpoint: read.get(ENDPOINT) ?? '',
    clientId: read.get(CLIENT_ID) ?? '',
    secret: read.get(CREDENTIAL) ?? '',
    exchange: known,
  };
}

function named(given: readonly string[], wanted: readonly string[]): Map<string, string> {
  const read = new Map<string, string>();
  const rest = [...given];
  for (let flag = rest.shift(); flag !== undefined; flag = rest.shift()) {
    if (!wanted.includes(flag)) {
      throw new UnusableArgumentsError(`\`${flag}\` is no argument of this fixture`);
    }
    const value = rest.shift();
    if (value === undefined) {
      throw new UnusableArgumentsError(`\`${flag}\` was given no value`);
    }
    read.set(flag, value);
  }
  const missing = wanted.filter((flag) => !read.has(flag));
  if (missing.length > 0) {
    throw new UnusableArgumentsError(`these arguments are missing: ${missing.join(' ')}`);
  }
  return read;
}
