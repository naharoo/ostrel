import { ReconnectBackoff } from './backoff.js';
import { Bounds } from './bounds.js';
import {
  ConfigError,
  PROCESS_ENVIRONMENT,
  resolve,
  type Environment,
  type Settings,
} from './config.js';
import { Ostrel } from './ostrel.js';
import { SDK_NAME, SDK_VERSION } from './runtime.js';
import { RUNTIME_TIME, type Time } from './time.js';
import { ClientTokens, type TokenSource } from './token.js';
import { httpTokenSource } from './token-source.js';
import { Connection } from './wire/connection.js';
import { Gateway } from './wire/gateway.js';
import { Pool, type Dialer } from './wire/pool.js';

/** What a test replaces of the world a client connects in. */
export interface Surroundings {
  readonly environment?: Environment;
  readonly time?: Time;
  readonly tokenSource?: TokenSource;
  readonly backoff?: ReconnectBackoff;
}

function authorityOf(path: string | undefined, environment: Environment): string | undefined {
  if (path === undefined) {
    return undefined;
  }
  try {
    return environment.readFile(path);
  } catch (error) {
    const reason = (error as NodeJS.ErrnoException).code ?? 'unreadable';
    throw new ConfigError(`cannot read the certificate authority from \`${path}\`: ${reason}`);
  }
}

/**
 * The gateway these settings, completed by the environment, describe, with its first access token fetched, so that a
 * credential the token endpoint refuses is known before the first call.
 */
export async function gatewayOf(settings: Settings, surroundings: Surroundings): Promise<Gateway> {
  const environment = surroundings.environment ?? PROCESS_ENVIRONMENT;
  const time = surroundings.time ?? RUNTIME_TIME;
  const config = resolve(settings, environment);
  Bounds.check(config.bounds);
  const { endpoint } = config;
  const authority = authorityOf(config.certificateAuthority, environment);
  const dialer: Dialer = {
    dial: (signal) =>
      Connection.open({
        host: endpoint.host,
        port: endpoint.port,
        signal,
        ...(endpoint.isTls ? { tls: authority === undefined ? {} : { authority } } : {}),
      }),
  };
  const tokens = new ClientTokens(
    config.credentials,
    config.tokenEndpoint,
    surroundings.tokenSource ??
      httpTokenSource(config.tokenEndpoint, config.certificateAuthority, time),
    time,
  );
  const gateway = new Gateway({
    pool: new Pool(dialer, time, config.bounds.connectMs),
    tokens,
    time,
    bounds: config.bounds,
    backoff: surroundings.backoff ?? ReconnectBackoff.uniform(),
    sdk: `${SDK_NAME}/${SDK_VERSION}`,
  });
  await tokens.token();
  return gateway;
}

/**
 * The client these settings, completed by the environment, describe, with its first access token fetched, so that a
 * credential the token endpoint refuses is known before the first call.
 */
export async function connect(
  settings: Settings = {},
  surroundings: Surroundings = {},
): Promise<Ostrel> {
  return new Ostrel(await gatewayOf(settings, surroundings));
}
