export const CONTAINER_DATA_PORT = 7700;
export const CONTAINER_CONTROL_PORT = 7790;

/** The ports a dev node chose for the data listener `dev` and for its control port. */
export interface BoundPorts {
  readonly data: number;
  readonly control: number;
}

const BOUND_MESSAGE = 'this node bound a port';
const READY_MESSAGE = 'this node is ready';
const DATA_LISTENER = 'dev';

/** The config of a dev node whose ports are all left to it: each is bound on loopback at port zero. */
export function binaryConfig(): string {
  return [
    'cluster:',
    '  name: dev',
    'backend:',
    '  kind: memory',
    'listeners:',
    `  - name: ${DATA_LISTENER}`,
    '    kind: grpc',
    '    bind: 127.0.0.1:0',
    'control:',
    '  bind: 127.0.0.1:0',
    'ops:',
    '  bind: 127.0.0.1:0',
    '',
  ].join('\n');
}

interface Said {
  readonly kind: string;
  readonly listener: string | undefined;
  readonly port: number;
}

function parsed(line: string): Record<string, unknown> | undefined {
  try {
    const value: unknown = JSON.parse(line);
    return typeof value === 'object' && value !== null
      ? (value as Record<string, unknown>)
      : undefined;
  } catch {
    return undefined;
  }
}

/** Whether any of `lines` is the node saying it is ready. */
export function saysReady(lines: readonly string[]): boolean {
  return lines.some((line) => parsed(line)?.['msg'] === READY_MESSAGE);
}

function saidBy(line: string): Said | undefined {
  const value = parsed(line);
  if (value === undefined) {
    return undefined;
  }
  const { msg, port, address, listener } = value;
  if (msg !== BOUND_MESSAGE || typeof port !== 'string' || typeof address !== 'string') {
    return undefined;
  }
  const number = /:(\d+)$/u.exec(address)?.[1];
  if (number === undefined) {
    return undefined;
  }
  return {
    kind: port,
    listener: typeof listener === 'string' ? listener : undefined,
    port: Number(number),
  };
}

/** The ports a node said it bound, once it has said both the control port and the data listener; not before. */
export function boundPorts(lines: readonly string[]): BoundPorts | undefined {
  const said = lines.map(saidBy).filter((one) => one !== undefined);
  const data = said.find((one) => one.kind === 'listener' && one.listener === DATA_LISTENER)?.port;
  const control = said.find((one) => one.kind === 'control')?.port;
  return data === undefined || control === undefined ? undefined : { data, control };
}

const LOOPBACK = '127.0.0.1';
const EVERY_INTERFACE = '0.0.0.0';

/** Where a container of a node is reached, and on which address of the Docker host its ports are published. */
export interface ContainerHost {
  readonly host: string;
  readonly publishOn: string;
}

/**
 * The Docker host a container's published ports are reached on: `TESTCONTAINERS_HOST_OVERRIDE` where set, as the
 * kits that stand on testcontainers read it, else the host of a `tcp://` or `ssh://` `DOCKER_HOST`, else loopback,
 * where docker is a local socket. A host that is not this machine can reach no port published on loopback only.
 */
export function containerHost(
  environment: Readonly<Record<string, string | undefined>>,
): ContainerHost {
  const override = environment['TESTCONTAINERS_HOST_OVERRIDE'];
  if (override !== undefined && override !== '') {
    return { host: override, publishOn: EVERY_INTERFACE };
  }
  const address = environment['DOCKER_HOST'];
  if (address === undefined || address === '') {
    return { host: LOOPBACK, publishOn: LOOPBACK };
  }
  const refused = new Error(`DOCKER_HOST is not an address: \`${address}\``);
  let url: URL;
  try {
    url = new URL(address);
  } catch {
    throw refused;
  }
  if (url.protocol === 'unix:' || url.protocol === 'npipe:') {
    return { host: LOOPBACK, publishOn: LOOPBACK };
  }
  const host = url.hostname.replace(/^\[(.*)\]$/u, '$1');
  if (host === '') {
    throw refused;
  }
  return { host, publishOn: EVERY_INTERFACE };
}

/** The host of `containerHost` as it is written in a URL: an address of IPv6 is in brackets. */
export function inUrl(host: string): string {
  return host.includes(':') ? `[${host}]` : host;
}

/** The arguments of `docker` that run the dev node of an image and publish its data and control ports on `publishOn`. */
export function containerRunArguments(
  image: string,
  name: string,
  publishOn: string = LOOPBACK,
): string[] {
  return [
    'run',
    '--detach',
    '--name',
    name,
    '--publish',
    `${publishOn}::${String(CONTAINER_DATA_PORT)}`,
    '--publish',
    `${publishOn}::${String(CONTAINER_CONTROL_PORT)}`,
    image,
    'dev',
    '--data-bind',
    `0.0.0.0:${String(CONTAINER_DATA_PORT)}`,
    '--control-bind',
    `0.0.0.0:${String(CONTAINER_CONTROL_PORT)}`,
  ];
}

/** The host port the first line of an answer of `docker port` names. */
export function portOfDockerAnswer(answer: string): number {
  const line = answer.split('\n', 1).join('');
  const port = /:(\d+)$/u.exec(line)?.[1];
  if (port === undefined) {
    throw new Error(`docker published no port: \`${line}\``);
  }
  return Number(port);
}
