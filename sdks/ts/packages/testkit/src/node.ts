import { execFile, spawn, type ChildProcess } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';

import {
  ClientId,
  ClientSecret,
  Endpoint,
  SDK_VERSION,
  connect,
  type Ostrel,
  type Settings,
} from '@naharoo/ostrel-sdk';

import { pushContract, type Contract } from './control.js';
import {
  CONTAINER_CONTROL_PORT,
  CONTAINER_DATA_PORT,
  binaryConfig,
  boundPorts,
  saysReady,
  type BoundPorts,
  containerHost,
  containerRunArguments,
  inUrl,
  portOfDockerAnswer,
} from './launch.js';
import { OutputLines, realDeadline, untilSaid, type Deadline } from './output.js';
import { httpAnswer, realClock, untilAnswering } from './reach.js';
import { resolveNodeSource, type NodeSource } from './node-source.js';

const run = promisify(execFile);

const READY_WAIT = 'it was ready';
const DEFAULT_READY_WITHIN_MS = 30_000;

/** The node could not be started. */
export class NodeStartError extends Error {
  override readonly name = 'NodeStartError';
}

/** What this kit does not do yet, because the runtime it stands on does not. */
export class TestkitSeamError extends Error {
  override readonly name = 'TestkitSeamError';
}

export interface NodeOptions {
  /**
   * Where `OSTREL_BIN`, `OSTREL_IMAGE`, `DOCKER_HOST` and `TESTCONTAINERS_HOST_OVERRIDE` are read from; the process
   * environment unless given.
   */
  readonly environment?: Readonly<Record<string, string | undefined>>;
  /** How long the node has to say it is ready, in milliseconds. */
  readonly readyWithinMs?: number;
  /** The `docker` that runs an image; the one on the path unless given. */
  readonly docker?: string;
}

export interface ClientOptions {
  /** The client the node admits; any id is, with no credentials. `dev` unless given. */
  readonly clientId?: string;
  /** Settings that win over the ones the node decides: its endpoint and the credentials of a dev node. */
  readonly settings?: Settings;
}

interface Running {
  readonly endpoint: string;
  readonly controlUrl: string;
  stop(): Promise<void>;
}

/** The ports a node said it bound, once it has said it is ready; a node that is ready without them is no node this kit can reach. */
function readyPorts(lines: readonly string[]): BoundPorts | undefined {
  if (!saysReady(lines)) {
    return undefined;
  }
  const ports = boundPorts(lines);
  if (ports === undefined) {
    throw new Error('it said it was ready without saying which ports it bound');
  }
  return ports;
}

/** Resolves with why `child` is gone: it could not be run, or it ended, as `ended` words it from how. */
function endOf(child: ChildProcess, ended: (how: string) => string): Promise<string> {
  return new Promise<string>((resolve) => {
    child.once('error', (error) => {
      resolve(error.message);
    });
    child.once('close', (code, signal) => {
      resolve(ended(code === null ? `signal ${String(signal)}` : `code ${String(code)}`));
    });
  });
}

async function startBinary(path: string, withinMs: number, deadline: Deadline): Promise<Running> {
  const directory = mkdtempSync(join(tmpdir(), 'ostrel-testkit-'));
  const config = join(directory, 'dev.yaml');
  writeFileSync(config, binaryConfig());
  const child: ChildProcess = spawn(path, ['--config', config, 'dev'], {
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const said = OutputLines.of(child.stdout);
  const complained = OutputLines.of(child.stderr);
  const ended = endOf(
    child,
    (how) => `it exited with ${how} before it was ready: ${complained.lines.join('\n').trim()}`,
  );
  const stop = (): Promise<void> => {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill('SIGKILL');
    }
    rmSync(directory, { recursive: true, force: true });
    return ended.then(() => undefined);
  };
  try {
    const { data, control } = await untilSaid(
      [said],
      readyPorts,
      READY_WAIT,
      withinMs,
      ended,
      deadline,
    );
    return {
      endpoint: `http://127.0.0.1:${String(data)}`,
      controlUrl: `http://127.0.0.1:${String(control)}`,
      stop,
    };
  } catch (error) {
    await stop();
    throw error;
  }
}

async function startImage(
  image: string,
  docker: string,
  environment: Readonly<Record<string, string | undefined>>,
  withinMs: number,
  deadline: Deadline,
): Promise<Running> {
  const { host, publishOn } = containerHost(environment);
  const name = `ostrel-testkit-${randomBytes(6).toString('hex')}`;
  await run(docker, containerRunArguments(image, name, publishOn));
  const logs = spawn(docker, ['logs', '--follow', name], { stdio: ['ignore', 'pipe', 'pipe'] });
  const said = [OutputLines.of(logs.stdout), OutputLines.of(logs.stderr)];
  const ended = endOf(
    logs,
    () =>
      `its log ended before it said it was ready: ${said
        .flatMap((lines) => lines.lines)
        .join('\n')
        .trim()}`,
  );
  const remove = async (): Promise<void> => {
    logs.kill('SIGKILL');
    await run(docker, ['rm', '--force', name]);
  };
  try {
    await untilSaid(
      said,
      (lines) => (saysReady(lines) ? true : undefined),
      READY_WAIT,
      withinMs,
      ended,
      deadline,
    );
    const published = async (port: number): Promise<number> =>
      portOfDockerAnswer((await run(docker, ['port', name, `${String(port)}/tcp`])).stdout);
    const data = await published(CONTAINER_DATA_PORT);
    const control = await published(CONTAINER_CONTROL_PORT);
    await untilAnswering(host, [data, control], httpAnswer, realClock, withinMs);
    return {
      endpoint: `http://${inUrl(host)}:${String(data)}`,
      controlUrl: `http://${inUrl(host)}:${String(control)}`,
      stop: remove,
    };
  } catch (error) {
    await remove();
    throw error;
  }
}

async function start(
  source: NodeSource,
  options: NodeOptions,
  deadline: Deadline,
): Promise<Running> {
  const withinMs = options.readyWithinMs ?? DEFAULT_READY_WITHIN_MS;
  try {
    return source.kind === 'binary'
      ? await startBinary(source.path, withinMs, deadline)
      : await startImage(
          source.reference,
          options.docker ?? 'docker',
          options.environment ?? process.env,
          withinMs,
          deadline,
        );
  } catch (error) {
    throw new NodeStartError(
      `the node could not be started from ${source.describe}: ${(error as Error).message}`,
    );
  }
}

let startedOn: (deadline: Deadline, options: NodeOptions) => Promise<OstrelNode>;

/**
 * `OstrelNode.start` with the bound of `readyWithinMs` on `deadline`, which a test of the kit moves. The package
 * does not export it, so that no option of the published API exists for the kit's own tests.
 */
export function startOnADeadline(deadline: Deadline, options: NodeOptions): Promise<OstrelNode> {
  return startedOn(deadline, options);
}

/** A dev node a test started, which it stops. */
export class OstrelNode {
  readonly source: NodeSource;
  /** Where a client reaches the data listener, `http://127.0.0.1:<port>`, or on the Docker host of a container. */
  readonly endpoint: string;
  /** Where the control port is, `http://127.0.0.1:<port>`. */
  readonly controlUrl: string;
  readonly #running: Running;
  #stopped = false;

  private constructor(source: NodeSource, running: Running) {
    this.source = source;
    this.endpoint = running.endpoint;
    this.controlUrl = running.controlUrl;
    this.#running = running;
  }

  /** Starts a dev node from `OSTREL_BIN`, `OSTREL_IMAGE` or the released image, and answers once it has said it is ready. */
  static start(options: NodeOptions = {}): Promise<OstrelNode> {
    return startOnADeadline(realDeadline, options);
  }

  static {
    startedOn = async (deadline, options) => {
      const source = resolveNodeSource(options.environment ?? process.env, SDK_VERSION);
      return new OstrelNode(source, await start(source, options, deadline));
    };
  }

  /** Pushes a contract through the control port, as `ostrel contract push` does. */
  push(contract: Contract): Promise<void> {
    return pushContract(this.controlUrl, contract);
  }

  /** A client connected to the node, as the client `dev` unless another is named. */
  client(options: ClientOptions = {}): Promise<Ostrel> {
    return connect({
      endpoint: Endpoint.parse(this.endpoint),
      auth: 'client_secret',
      clientId: ClientId.parse(options.clientId ?? 'dev'),
      clientSecret: ClientSecret.of('dev'),
      ...options.settings,
    });
  }

  /** A responder served from this process, registered with the node. */
  responder(): Promise<never> {
    return Promise.reject(
      new TestkitSeamError('a responder is not wired into this test kit: the runtime has none yet'),
    );
  }

  /** Stops the node; stopping it again does nothing. */
  async stop(): Promise<void> {
    if (!this.#stopped) {
      this.#stopped = true;
      await this.#running.stop();
    }
  }
}
