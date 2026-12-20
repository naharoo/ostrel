import { existsSync, readFileSync } from 'node:fs';
import { inspect } from 'node:util';

import { PrivateKey, PrivateKeyError } from './assertion.js';
import { Bounds } from './bounds.js';

export const ENV = {
  endpoint: 'OSTREL_ENDPOINT',
  tokenEndpoint: 'OSTREL_TOKEN_ENDPOINT',
  auth: 'OSTREL_AUTH',
  clientAssertionFile: 'OSTREL_CLIENT_ASSERTION_FILE',
  clientId: 'OSTREL_CLIENT_ID',
  clientSecret: 'OSTREL_CLIENT_SECRET',
  privateKey: 'OSTREL_PRIVATE_KEY',
  privateKeyFile: 'OSTREL_PRIVATE_KEY_FILE',
  keyId: 'OSTREL_KEY_ID',
  tlsCaFile: 'OSTREL_TLS_CA_FILE',
} as const;

/** Where a platform projects a federated client's assertion unless another file is named. */
export const DEFAULT_CLIENT_ASSERTION_FILE = '/var/run/secrets/ostrel/token';

const TOKEN_PATH = '/oauth2/token';

/** Why a client cannot be configured. */
export class ConfigError extends Error {
  override readonly name = 'ConfigError';
}

export class EndpointError extends Error {
  override readonly name = 'EndpointError';
}

const SCHEME = /^([A-Za-z][A-Za-z0-9+.-]*):\/\//;

/** The address of a gateway listener, or of the token endpoint it serves: an absolute `http` or `https` URI. */
export class Endpoint {
  readonly href: string;
  readonly host: string;
  readonly port: number;
  readonly isTls: boolean;

  private constructor(url: URL, isTls: boolean) {
    this.href = url.href;
    this.host = url.hostname.replace(/^\[(.*)\]$/, '$1');
    this.port = url.port === '' ? (isTls ? 443 : 80) : Number(url.port);
    this.isTls = isTls;
  }

  static parse(text: string): Endpoint {
    if (text === '') {
      throw new EndpointError('an endpoint is empty');
    }
    const scheme = SCHEME.exec(text)?.[1];
    if (scheme === undefined) {
      throw new EndpointError('an endpoint must name the scheme `http` or `https`');
    }
    if (scheme !== 'http' && scheme !== 'https') {
      throw new EndpointError(`\`${scheme}\` is no endpoint scheme; use \`http\` or \`https\``);
    }
    const authority = text.slice(scheme.length + 3).split(/[/?#]/, 1)[0] ?? '';
    if (authority === '' || authority.startsWith(':')) {
      throw new EndpointError('an endpoint must name a host');
    }
    let url: URL;
    try {
      url = new URL(text);
    } catch {
      throw new EndpointError('an endpoint is no uri');
    }
    return new Endpoint(url, scheme === 'https');
  }

  /** The token endpoint this endpoint serves, which a client uses unless it was given another one. */
  servingTokens(): Endpoint {
    return Endpoint.parse(`${this.href.replace(/\/+$/, '')}${TOKEN_PATH}`);
  }

  toString(): string {
    return this.href;
  }
}

/** Identifies the client a caller authenticates as, e.g. `system:serviceaccount:payments:billing-worker`. */
export class ClientId {
  readonly value: string;

  private constructor(value: string) {
    this.value = value;
  }

  static parse(text: string): ClientId {
    if (text === '') {
      throw new ConfigError('a client id is empty');
    }
    if (/\s/u.test(text)) {
      throw new ConfigError('a client id contains whitespace');
    }
    return new ClientId(text);
  }

  toString(): string {
    return this.value;
  }
}

/** The secret of a client that authenticates with one. Never printed. */
export class ClientSecret {
  readonly #secret: string;

  private constructor(secret: string) {
    this.#secret = secret;
  }

  static of(secret: string): ClientSecret {
    if (secret === '') {
      throw new ConfigError('a client secret is empty');
    }
    return new ClientSecret(secret);
  }

  expose(): string {
    return this.#secret;
  }

  toString(): string {
    return 'ClientSecret(<redacted>)';
  }

  toJSON(): string {
    return this.toString();
  }

  [inspect.custom](): string {
    return this.toString();
  }
}

export type AuthMethod = 'federation' | 'client_secret' | 'private_key_jwt';
const AUTH_METHODS: readonly AuthMethod[] = ['federation', 'client_secret', 'private_key_jwt'];

/** What a client proves its identity with at the token endpoint. */
export type Credentials =
  | {
      readonly method: 'federation';
      readonly assertionFile: string;
      readonly clientId: ClientId | undefined;
    }
  | { readonly method: 'client_secret'; readonly clientId: ClientId; readonly secret: ClientSecret }
  | { readonly method: 'private_key_jwt'; readonly clientId: ClientId; readonly key: PrivateKey };

/** The configuration of one client, with every setting resolved. */
export interface Config {
  readonly endpoint: Endpoint;
  readonly tokenEndpoint: Endpoint;
  readonly credentials: Credentials;
  /** The file holding the certificate authority that signed the gateway's certificate, replacing the system roots. */
  readonly certificateAuthority: string | undefined;
  readonly bounds: Bounds;
}

/** The settings given in code, each winning over the environment variable of the same setting. */
export interface Settings {
  readonly endpoint?: Endpoint;
  readonly tokenEndpoint?: Endpoint;
  readonly auth?: AuthMethod;
  readonly clientAssertionFile?: string;
  readonly clientId?: ClientId;
  readonly clientSecret?: ClientSecret;
  readonly privateKey?: PrivateKey;
  readonly privateKeyFile?: string;
  readonly keyId?: string;
  readonly certificateAuthority?: string;
  readonly bounds?: Bounds;
}

/** Where the settings that were not given in code are read from. */
export interface Environment {
  var(key: string): string | undefined;
  fileExists(path: string): boolean;
  readFile(path: string): string;
}

export const PROCESS_ENVIRONMENT: Environment = {
  var: (key) => process.env[key],
  fileExists: (path) => existsSync(path),
  readFile: (path) => readFileSync(path, 'utf8'),
};

/** The configuration these settings and `environment` describe together. */
export function resolve(settings: Settings, environment: Environment): Config {
  const read = reader(environment);
  const endpoint = settings.endpoint ?? read.endpoint(ENV.endpoint);
  if (endpoint === undefined) {
    throw new ConfigError(`\`${ENV.endpoint}\` is required and names the gateway a caller reaches`);
  }
  const tokenEndpoint =
    settings.tokenEndpoint ?? read.endpoint(ENV.tokenEndpoint) ?? endpoint.servingTokens();
  const certificateAuthority = settings.certificateAuthority ?? read.setting(ENV.tlsCaFile);
  const bounds = settings.bounds ?? Bounds.DEFAULT;
  Bounds.check(bounds);
  return {
    endpoint,
    tokenEndpoint,
    credentials: credentials(settings, environment, read),
    certificateAuthority,
    bounds,
  };
}

interface Reader {
  setting(key: string): string | undefined;
  endpoint(key: string): Endpoint | undefined;
  clientId(key: string): ClientId | undefined;
}

function reader(environment: Environment): Reader {
  const setting = (key: string): string | undefined => {
    const value = environment.var(key);
    if (value === '') {
      throw new ConfigError(`\`${key}\` is set to nothing`);
    }
    return value;
  };
  const parsed = <T>(key: string, noun: string, parse: (text: string) => T): T | undefined => {
    const value = setting(key);
    if (value === undefined) {
      return undefined;
    }
    try {
      return parse(value);
    } catch (error) {
      throw new ConfigError(`\`${key}\` is no ${noun}: ${(error as Error).message}`);
    }
  };
  return {
    setting,
    endpoint: (key) => parsed(key, 'endpoint', (text) => Endpoint.parse(text)),
    clientId: (key) => parsed(key, 'client id', (text) => ClientId.parse(text)),
  };
}

function credentials(settings: Settings, environment: Environment, read: Reader): Credentials {
  const assertionFile =
    settings.clientAssertionFile ??
    read.setting(ENV.clientAssertionFile) ??
    DEFAULT_CLIENT_ASSERTION_FILE;
  const named = settings.auth ?? authMethod(read.setting(ENV.auth));
  const method =
    named ??
    (environment.fileExists(assertionFile)
      ? 'federation'
      : fail(
          `no client authentication method: set \`${ENV.auth}\`, or project a client assertion into \`${assertionFile}\``,
        ));
  const clientId = settings.clientId ?? read.clientId(ENV.clientId);
  const needsClientId = (): ClientId =>
    clientId ??
    fail(`\`${method}\` needs the id of the client it belongs to, in \`${ENV.clientId}\``);
  switch (method) {
    case 'federation':
      return { method, assertionFile, clientId };
    case 'client_secret': {
      const id = needsClientId();
      const secret =
        settings.clientSecret ??
        optionally(read.setting(ENV.clientSecret), (text) => ClientSecret.of(text)) ??
        fail(`\`client_secret\` needs the client's secret, in \`${ENV.clientSecret}\``);
      return { method, clientId: id, secret };
    }
    case 'private_key_jwt': {
      const id = needsClientId();
      return { method, clientId: id, key: privateKey(settings, environment, read) };
    }
  }
}

function optionally<T>(value: string | undefined, make: (text: string) => T): T | undefined {
  return value === undefined ? undefined : make(value);
}

function fail(message: string): never {
  throw new ConfigError(message);
}

function authMethod(value: string | undefined): AuthMethod | undefined {
  if (value === undefined) {
    return undefined;
  }
  return (
    AUTH_METHODS.find((method) => method === value) ??
    fail(
      `\`${ENV.auth}\` is \`${value}\`, which is no client authentication method; use \`federation\`, \`client_secret\` or \`private_key_jwt\``,
    )
  );
}

function privateKey(settings: Settings, environment: Environment, read: Reader): PrivateKey {
  const key = settings.privateKey ?? keyFromSettingsOrEnvironment(settings, environment, read);
  const keyId = settings.keyId ?? read.setting(ENV.keyId);
  return keyId === undefined ? key : key.withKeyId(keyId);
}

function keyFromSettingsOrEnvironment(
  settings: Settings,
  environment: Environment,
  read: Reader,
): PrivateKey {
  if (settings.privateKeyFile !== undefined) {
    return keyInFile(environment, settings.privateKeyFile);
  }
  const text = read.setting(ENV.privateKey);
  const file = read.setting(ENV.privateKeyFile);
  if (text !== undefined && file !== undefined) {
    return fail(
      `\`${ENV.privateKey}\` and \`${ENV.privateKeyFile}\` are both set; set one of them`,
    );
  }
  if (text !== undefined) {
    return parsedKey(text, `\`${ENV.privateKey}\``);
  }
  if (file !== undefined) {
    return keyInFile(environment, file);
  }
  return fail(
    `\`private_key_jwt\` needs the client's private JWK, in \`${ENV.privateKey}\` or \`${ENV.privateKeyFile}\``,
  );
}

function keyInFile(environment: Environment, path: string): PrivateKey {
  let text: string;
  try {
    text = environment.readFile(path);
  } catch (error) {
    const reason = (error as NodeJS.ErrnoException).code ?? 'unreadable';
    throw new ConfigError(`cannot read the private key from \`${path}\`: ${reason}`);
  }
  return parsedKey(text, `\`${path}\``);
}

function parsedKey(text: string, origin: string): PrivateKey {
  try {
    return PrivateKey.fromJwk(text);
  } catch (error) {
    throw new ConfigError(
      `the private key in ${origin} is unusable: ${(error as PrivateKeyError).message}`,
    );
  }
}
