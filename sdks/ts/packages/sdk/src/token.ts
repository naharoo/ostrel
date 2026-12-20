import { inspect } from 'node:util';

import type { ClientId, Credentials, Endpoint } from './config.js';
import type { Time } from './time.js';

const CLIENT_CREDENTIALS = 'client_credentials';
const JWT_BEARER = 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer';
const REFUSALS: readonly number[] = [400, 401];
const ISSUED = 200;
const SERVER_ERRORS = 500;

/** The access token a client authenticates its RPCs with. Never printed. */
export class AccessToken {
  readonly #token: string;

  constructor(token: string) {
    this.#token = token;
  }

  expose(): string {
    return this.#token;
  }

  toString(): string {
    return 'AccessToken(<redacted>)';
  }

  toJSON(): string {
    return this.toString();
  }

  [inspect.custom](): string {
    return this.toString();
  }
}

/** The form fields of a client credentials grant, in the order the endpoint reads them. Prints only the names. */
export class TokenForm {
  readonly fields: readonly (readonly [string, string])[];

  constructor(fields: readonly (readonly [string, string])[]) {
    this.fields = fields;
  }

  toString(): string {
    return `TokenForm(${this.fields.map(([name]) => name).join(', ')})`;
  }

  toJSON(): string {
    return this.toString();
  }

  [inspect.custom](): string {
    return this.toString();
  }
}

export interface EndpointAnswer {
  readonly status: number;
  readonly body: Uint8Array;
}

/** Where a client's access tokens come from: the file its assertion is projected into, and the token endpoint. */
export interface TokenSource {
  readFile(path: string): Promise<Uint8Array>;
  ask(form: TokenForm, signal: AbortSignal): Promise<EndpointAnswer>;
}

export type TokenErrorKind =
  | 'assertion_unreadable'
  | 'assertion_not_text'
  | 'assertion_empty'
  | 'endpoint_unreachable'
  | 'endpoint_failed'
  | 'refused'
  | 'unexpected_status'
  | 'malformed';

/** Why a client has no access token. */
export class TokenError extends Error {
  override readonly name = 'TokenError';
  readonly kind: TokenErrorKind;

  constructor(kind: TokenErrorKind, message: string) {
    super(message);
    this.kind = kind;
  }

  /** The token endpoint could not be reached at all. */
  static unreachable(cause: string): TokenError {
    return new TokenError('endpoint_unreachable', `the token endpoint cannot be reached: ${cause}`);
  }

  /** Whether asking again may be answered differently: the endpoint could not be reached, or failed on its side. */
  get isTransient(): boolean {
    return this.kind === 'endpoint_unreachable' || this.kind === 'endpoint_failed';
  }
}

/** Whether the error is a failure to get a token. */
export function isTokenError(error: unknown): error is TokenError {
  return error instanceof TokenError;
}

const MALFORMED = "the token endpoint's answer is no token response: ";

function malformed(why: string): TokenError {
  return new TokenError('malformed', `${MALFORMED}${why}`);
}

interface Held {
  readonly token: AccessToken;
  readonly renewAtMs: number;
}

/** The access tokens of one client, with the rules of when a new one is fetched. */
export class ClientTokens {
  readonly #credentials: Credentials;
  readonly #tokenEndpoint: Endpoint;
  readonly #source: TokenSource;
  readonly #time: Time;
  readonly #wallAtStart: number;
  readonly #startedAt: number;
  #held: Held | undefined;
  #fetching: Promise<AccessToken> | undefined;
  #generation = 0;

  constructor(credentials: Credentials, tokenEndpoint: Endpoint, source: TokenSource, time: Time) {
    this.#credentials = credentials;
    this.#tokenEndpoint = tokenEndpoint;
    this.#source = source;
    this.#time = time;
    this.#wallAtStart = time.wallMs();
    this.#startedAt = time.now();
  }

  /** The token the next RPC carries: the held one until its renewal point, a freshly fetched one after that. */
  token(): Promise<AccessToken> {
    if (this.#held !== undefined && this.#time.now() < this.#held.renewAtMs) {
      return Promise.resolve(this.#held.token);
    }
    this.#fetching ??= this.#fetch();
    return this.#fetching;
  }

  /** Drops the held token and any fetch in flight, so the next ask fetches one. */
  renew(): void {
    this.#held = undefined;
    this.#fetching = undefined;
    this.#generation += 1;
  }

  async #fetch(): Promise<AccessToken> {
    const generation = this.#generation;
    try {
      const form = await this.#grant();
      const answer = await this.#source.ask(form, new AbortController().signal);
      const { token, lifetimeMs } = issued(answer);
      if (this.#generation === generation) {
        this.#held = { token, renewAtMs: this.#time.now() + (lifetimeMs / 3) * 2 };
      }
      return token;
    } finally {
      if (this.#generation === generation) {
        this.#fetching = undefined;
      }
    }
  }

  /** The wall time, counted from the wall time read at the start by what the monotonic reading has counted since. */
  #wallNow(): number {
    return this.#wallAtStart + (this.#time.now() - this.#startedAt);
  }

  async #grant(): Promise<TokenForm> {
    const credentials = this.#credentials;
    switch (credentials.method) {
      case 'federation': {
        const assertion = await this.#assertion(credentials.assertionFile);
        return federated(assertion, credentials.clientId);
      }
      case 'client_secret':
        return new TokenForm([
          ['grant_type', CLIENT_CREDENTIALS],
          ['client_id', credentials.clientId.value],
          ['client_secret', credentials.secret.expose()],
        ]);
      case 'private_key_jwt': {
        const assertion = credentials.key.assertion(
          credentials.clientId,
          this.#tokenEndpoint,
          this.#wallNow(),
          crypto.randomUUID(),
        );
        return new TokenForm([
          ['grant_type', CLIENT_CREDENTIALS],
          ['client_assertion_type', JWT_BEARER],
          ['client_assertion', assertion],
          ['client_id', credentials.clientId.value],
        ]);
      }
    }
  }

  async #assertion(path: string): Promise<string> {
    let contents: Uint8Array;
    try {
      contents = await this.#source.readFile(path);
    } catch (error) {
      const reason = (error as NodeJS.ErrnoException).code ?? 'unreadable';
      throw new TokenError(
        'assertion_unreadable',
        `cannot read the client assertion from \`${path}\`: ${reason}`,
      );
    }
    let text: string;
    try {
      text = new TextDecoder('utf-8', { fatal: true }).decode(contents);
    } catch {
      throw new TokenError('assertion_not_text', `the client assertion in \`${path}\` is not text`);
    }
    const assertion = text.trim();
    if (assertion === '') {
      throw new TokenError('assertion_empty', `the client assertion in \`${path}\` is empty`);
    }
    return assertion;
  }
}

function federated(assertion: string, clientId: ClientId | undefined): TokenForm {
  return new TokenForm([
    ['grant_type', CLIENT_CREDENTIALS],
    ['client_assertion_type', JWT_BEARER],
    ['client_assertion', assertion],
    ...(clientId === undefined ? [] : ([['client_id', clientId.value]] as const)),
  ]);
}

function unexpected(status: number): TokenError {
  return new TokenError(
    status >= SERVER_ERRORS ? 'endpoint_failed' : 'unexpected_status',
    `the token endpoint answered ${String(status)}, which is no token response`,
  );
}

function json(body: Uint8Array): Record<string, unknown> | undefined {
  try {
    const parsed: unknown = JSON.parse(new TextDecoder().decode(body));
    return typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : undefined;
  } catch {
    return undefined;
  }
}

/** What the endpoint's answer issued: the token and how long it lives. */
function issued(answer: EndpointAnswer): { token: AccessToken; lifetimeMs: number } {
  if (REFUSALS.includes(answer.status)) {
    return refuse(answer);
  }
  if (answer.status !== ISSUED) {
    throw unexpected(answer.status);
  }
  const body = json(answer.body);
  if (body === undefined) {
    throw malformed('it cannot be read as one');
  }
  const { access_token: token, expires_in: lifetime } = body;
  if (token === undefined) {
    throw malformed('it names no access token');
  }
  if (typeof token !== 'string' || (lifetime !== undefined && !isSeconds(lifetime))) {
    throw malformed('it cannot be read as one');
  }
  if (token === '') {
    throw malformed('its access token is empty');
  }
  if (lifetime === undefined) {
    throw malformed('it says nothing about how long its token lives, so the sdk cannot renew it');
  }
  if (lifetime === 0) {
    throw malformed('its access token lives for no time at all');
  }
  return { token: new AccessToken(token), lifetimeMs: lifetime * 1000 };
}

function isSeconds(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0;
}

function refuse(answer: EndpointAnswer): never {
  const body = json(answer.body);
  const error = body?.['error'];
  if (typeof error !== 'string') {
    throw unexpected(answer.status);
  }
  const description = body?.['error_description'];
  const detail =
    typeof description === 'string' && description !== '' ? `${error}: ${description}` : error;
  throw new TokenError('refused', `the token endpoint refused the client's credentials: ${detail}`);
}
