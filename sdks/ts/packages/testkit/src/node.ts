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
  type BoundPorts,
  containerRunArguments,
  portOfDockerAnswer,
} from './launch.js';
import { resolveNodeSource, type NodeSource } from './node-source.js';

const run = promisify(execFile);

const READY_PATH = '/api/v1/contracts';
const DEFAULT_READY_WITHIN_MS = 30_000;
const PROBE_PAUSE_MS = 25;

/** The node could not be started. */
export class NodeStartError extends Error {
  override readonly name = 'NodeStartError';
}

/** What this kit does not do yet, because the runtime it stands on does not. */
export class TestkitSeamError extends Error {
  override readonly name = 'TestkitSeamError';
}

export interface NodeOptions {
  /** Where `OSTREL_BIN` and `OSTREL_IMAGE` are read from; the process environment unless given. */
  readonly environment?: Readonly<Record<string, string | undefined>>;
  /** How long the control port has to answer, in milliseconds. */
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

async function answers(controlUrl: string): Promise<boolean> {
  try {
    const answer = await fetch(`${controlUrl}${READY_PATH}`, {
      signal: AbortSignal.timeout(1_000),
    });
    return answer.status === 200;
  } catch {
    return false;
  }
}

/** Resolves once the control port answers 200, or says why it will not: the process ended first, or the time is up. */
async function untilReady(
  controlUrl: string,
  withinMs: number,
  ended: Promise<string>,
): Promise<void> {
  const deadline = Date.now() + withinMs;
  const never = Symbol('not ended');
  for (;;) {
    if (await answers(controlUrl)) {
      return;
    }
    if (Date.now() >= deadline) {
      throw new Error(
        `its control port did not answer GET ${READY_PATH} with 200 within ${String(withinMs)} ms`,
      );
    }
    const first = await Promise.race([
      ended,
      new Promise<typeof never>((resolve) => {
        setTimeout(() => {
          resolve(never);
        }, PROBE_PAUSE_MS);
      }),
    ]);
    if (first !== never) {
      throw new Error(first);
    }
  }
}

/** Resolves with the ports the node says it bound, or says why it will not: the process ended first, or the time is up. */
function untilBound(
  child: ChildProcess,
  withinMs: number,
  ended: Promise<string>,
): Promise<BoundPorts> {
  const lines: string[] = [];
  let pending = '';
  return new Promise<BoundPorts>((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new Error(`it did not say which ports it bound within ${String(withinMs)} ms`));
    }, withinMs);
    void ended.then((why) => {
      clearTimeout(timer);
      reject(new Error(why));
    });
    child.stdout?.on('data', (chunk: Buffer) => {
      const parts = (pending + chunk.toString('utf8')).split('\n');
      pending = parts.pop() ?? '';
      lines.push(...parts);
      const ports = boundPorts(lines);
      if (ports !== undefined) {
        clearTimeout(timer);
        resolve(ports);
      }
    });
  });
}

async function startBinary(path: string, withinMs: number): Promise<Running> {
  const directory = mkdtempSync(join(tmpdir(), 'ostrel-testkit-'));
  const config = join(directory, 'dev.yaml');
  writeFileSync(config, binaryConfig());
  const child: ChildProcess = spawn(path, ['--config', config, 'dev'], {
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let printed = '';
  child.stderr?.on('data', (chunk: Buffer) => {
    printed += chunk.toString('utf8');
  });
  const ended = new Promise<string>((resolve) => {
    child.once('error', (error) => {
      resolve(error.message);
    });
    child.once('close', (code, signal) => {
      const how = code === null ? `signal ${String(signal)}` : `code ${String(code)}`;
      resolve(`it exited with ${how} before it answered: ${printed.trim()}`);
    });
  });
  const stop = (): Promise<void> => {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill('SIGKILL');
    }
    rmSync(directory, { recursive: true, force: true });
    return ended.then(() => undefined);
  };
  try {
    const { data, control } = await untilBound(child, withinMs, ended);
    const controlUrl = `http://127.0.0.1:${String(control)}`;
    await untilReady(controlUrl, withinMs, ended);
    return { endpoint: `http://127.0.0.1:${String(data)}`, controlUrl, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}

async function startImage(image: string, docker: string, withinMs: number): Promise<Running> {
  const name = `ostrel-testkit-${randomBytes(6).toString('hex')}`;
  await run(docker, containerRunArguments(image, name));
  const remove = async (): Promise<void> => {
    await run(docker, ['rm', '--force', name]);
  };
  try {
    const published = async (port: number): Promise<number> =>
      portOfDockerAnswer((await run(docker, ['port', name, `${String(port)}/tcp`])).stdout);
    const data = await published(CONTAINER_DATA_PORT);
    const control = await published(CONTAINER_CONTROL_PORT);
    const controlUrl = `http://127.0.0.1:${String(control)}`;
    await untilReady(controlUrl, withinMs, new Promise<string>(() => undefined));
    return { endpoint: `http://127.0.0.1:${String(data)}`, controlUrl, stop: remove };
  } catch (error) {
    await remove();
    throw error;
  }
}

async function start(source: NodeSource, options: NodeOptions): Promise<Running> {
  const withinMs = options.readyWithinMs ?? DEFAULT_READY_WITHIN_MS;
  try {
    return source.kind === 'binary'
      ? await startBinary(source.path, withinMs)
      : await startImage(source.reference, options.docker ?? 'docker', withinMs);
  } catch (error) {
    throw new NodeStartError(
      `the node could not be started from ${source.describe}: ${(error as Error).message}`,
    );
  }
}

/** A dev node a test started, which it stops. */
export class OstrelNode {
  readonly source: NodeSource;
  /** Where a client reaches the data listener, `http://127.0.0.1:<port>`. */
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

  /** Starts a dev node from `OSTREL_BIN`, `OSTREL_IMAGE` or the released image, and answers once it is ready. */
  static async start(options: NodeOptions = {}): Promise<OstrelNode> {
    const source = resolveNodeSource(options.environment ?? process.env, SDK_VERSION);
    return new OstrelNode(source, await start(source, options));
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
