import { existsSync, readFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import { createServer as createSocketServer, type AddressInfo } from 'node:net';

import { afterEach, describe, expect, it, vi } from 'vitest';

import { containerRunArguments } from './launch.js';
import {
  NodeStartError,
  OstrelNode,
  TestkitSeamError,
  startOnADeadline,
  type NodeOptions,
} from './node.js';
import { OutputLines } from './output.js';
import { ANSWERED, fakeDirectory, type FakeDirectory } from './testing/fake-node.js';
import { ManualDeadline } from './testing/manual-deadline.js';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

async function started(fake: FakeDirectory, options: { readyWithinMs?: number } = {}) {
  const node = await OstrelNode.start({ environment: { OSTREL_BIN: fake.ostrel }, ...options });
  cleanups.push(() => node.stop());
  return node;
}

/**
 * Resolves once the kit has taken in a whole line of what it reads that contains `text`. It is watched from
 * before the start, because the kit reads what a node said from the moment it spawns it.
 */
function untilTheKitHasRead(text: string): Promise<void> {
  const feed: (this: OutputLines, chunk: string) => void = Reflect.get(
    OutputLines.prototype,
    'feed',
  );
  return new Promise<void>((resolve) => {
    const spy = vi.spyOn(OutputLines.prototype, 'feed').mockImplementation(function (
      this: OutputLines,
      chunk: string,
    ) {
      feed.call(this, chunk);
      if (this.lines.some((line) => line.includes(text))) {
        resolve();
      }
    });
    cleanups.push(() => {
      spy.mockRestore();
    });
  });
}

/**
 * The start a node is given a bound for, with the bound running out once the kit is waiting on the node and,
 * where `readFirst` is given, has read what that waits for: the bound is the thing that ends the wait of a kit
 * that is right, and it must not end it before the node did what a wrong kit would have taken as ready.
 */
async function startedUntilTheBoundRunsOut(
  options: NodeOptions,
  deadline: ManualDeadline,
  readFirst: Promise<void> = Promise.resolve(),
): ReturnType<typeof OstrelNode.start> {
  const starting = startOnADeadline(deadline, options);
  const settled = starting.then(
    () => undefined,
    () => undefined,
  );
  await Promise.race([deadline.armed().then(() => readFirst), settled]);
  deadline.elapse();
  await settled;
  return starting;
}

const isRunning = (pid: number): boolean => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

describe('a node started from a local binary', () => {
  it('is the dev node on ports of its own, ready once it says it is ready', async () => {
    const fake = fakeDirectory();
    const node = await started(fake);
    expect(node.source).toEqual({
      kind: 'binary',
      path: fake.ostrel,
      describe: `OSTREL_BIN=${fake.ostrel}`,
    });
    expect(node.endpoint).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/);
    expect(node.controlUrl).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/);
    expect(node.endpoint).not.toBe(node.controlUrl);
    const args = fake.record('args')[0] as string[];
    expect(args.slice(0, 1)).toEqual(['--config']);
    expect(args.slice(2)).toEqual(['dev']);
  });

  it('takes a contract through its control port', async () => {
    const fake = fakeDirectory();
    const node = await started(fake);
    await node.push({ package: 'acme.orders.v1', descriptorSet: Uint8Array.of(1, 2, 3) });
    expect(fake.record('seen')).toEqual([
      {
        push: { package: 'acme.orders.v1', descriptor_set: 'AQID', force: false },
        authorization: 'Bearer dev',
      },
    ]);
  });

  it('gives a client that is connected as the client it is told to be, with its first token fetched', async () => {
    const fake = fakeDirectory();
    const node = await started(fake);
    const client = await node.client({ clientId: 'billing' });
    expect(client).toBeDefined();
    const [seen] = fake.record('seen') as [{ token: string }];
    expect(new URLSearchParams(seen.token).get('client_id')).toBe('billing');
  });

  it('gives a client that is the client dev where it is told nothing', async () => {
    const fake = fakeDirectory();
    const node = await started(fake);
    await node.client();
    const [seen] = fake.record('seen') as [{ token: string }];
    expect(new URLSearchParams(seen.token).get('client_id')).toBe('dev');
  });

  it('is gone when it is stopped, and stopping it again is no error', async () => {
    const fake = fakeDirectory();
    const node = await started(fake);
    const processId = Number(readFileSync(`${fake.directory}/pid`, 'utf8'));
    expect(isRunning(processId)).toBe(true);
    await node.stop();
    expect(isRunning(processId)).toBe(false);
    await node.stop();
  });

  it('is not started where the binary exits first, and says what it printed', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'exit');
    await expect(OstrelNode.start({ environment: { OSTREL_BIN: fake.ostrel } })).rejects.toThrow(
      new NodeStartError(
        `the node could not be started from OSTREL_BIN=${fake.ostrel}: it exited with code 3 before it was ready: boom: the node cannot start`,
      ),
    );
  });

  it('is not started where the binary is ended by a signal first, and says which', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'killed');
    await expect(OstrelNode.start({ environment: { OSTREL_BIN: fake.ostrel } })).rejects.toThrow(
      new NodeStartError(
        `the node could not be started from OSTREL_BIN=${fake.ostrel}: it exited with signal SIGKILL before it was ready: `,
      ),
    );
  });

  it('takes its source from the environment of the process where none is given', async () => {
    const fake = fakeDirectory();
    vi.stubEnv('OSTREL_BIN', fake.ostrel);
    cleanups.push(() => {
      vi.unstubAllEnvs();
    });
    const node = await OstrelNode.start();
    cleanups.push(() => node.stop());
    expect(node.source).toEqual({
      kind: 'binary',
      path: fake.ostrel,
      describe: `OSTREL_BIN=${fake.ostrel}`,
    });
  });

  it('is not started where the binary does not exist', async () => {
    await expect(
      OstrelNode.start({ environment: { OSTREL_BIN: '/nonexistent/ostrel' } }),
    ).rejects.toThrow(
      /the node could not be started from OSTREL_BIN=\/nonexistent\/ostrel: .*ENOENT/u,
    );
  });

  it('is not started where the node does not say it is ready within the time it is given', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'silent');
    await expect(
      startedUntilTheBoundRunsOut(
        { environment: { OSTREL_BIN: fake.ostrel }, readyWithinMs: 400 },
        new ManualDeadline(),
      ),
    ).rejects.toThrow(
      new NodeStartError(
        `the node could not be started from OSTREL_BIN=${fake.ostrel}: it did not say it was ready within 400 ms`,
      ),
    );
  });

  it('is not started where the node ends after it said its ports and before it is ready', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'dies');
    await expect(OstrelNode.start({ environment: { OSTREL_BIN: fake.ostrel } })).rejects.toThrow(
      new NodeStartError(
        `the node could not be started from OSTREL_BIN=${fake.ostrel}: it exited with code 5 before it was ready: it went away`,
      ),
    );
  });

  it('is not started where the node says nothing within the time it is given', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'mute');
    await expect(
      startedUntilTheBoundRunsOut(
        { environment: { OSTREL_BIN: fake.ostrel }, readyWithinMs: 400 },
        new ManualDeadline(),
      ),
    ).rejects.toThrow(
      new NodeStartError(
        `the node could not be started from OSTREL_BIN=${fake.ostrel}: it did not say it was ready within 400 ms`,
      ),
    );
  });

  it('is not taken as ready where its control port answers and it has not said it is ready', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'early');
    const answered = untilTheKitHasRead(ANSWERED);
    const outcome = await startedUntilTheBoundRunsOut(
      { environment: { OSTREL_BIN: fake.ostrel }, readyWithinMs: 400 },
      new ManualDeadline(),
      answered,
    ).then(
      async (node) => {
        await node.stop();
        return 'started';
      },
      (error: unknown) => (error as Error).message,
    );
    expect(outcome).toBe(
      `the node could not be started from OSTREL_BIN=${fake.ostrel}: it did not say it was ready within 400 ms`,
    );
  });

  it('is not started where it says it is ready without saying which ports it bound', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'portless');
    await expect(OstrelNode.start({ environment: { OSTREL_BIN: fake.ostrel } })).rejects.toThrow(
      new NodeStartError(
        `the node could not be started from OSTREL_BIN=${fake.ostrel}: it said it was ready without saying which ports it bound`,
      ),
    );
  });

  it('is ready at a line that reaches the kit in two pieces', async () => {
    const fake = fakeDirectory();
    fake.set('mode', 'chunked');
    await started(fake);
  });

  it('refuses to be a responder until the runtime has one, and says so', async () => {
    const fake = fakeDirectory();
    const node = await started(fake);
    await expect(node.responder()).rejects.toThrow(
      new TestkitSeamError('a responder is not wired into this test kit: the runtime has none yet'),
    );
  });
});

describe('a node started from an image', () => {
  async function published(fake: FakeDirectory): Promise<{ data: number; control: number }> {
    const servers: Server[] = [];
    const listening = async (): Promise<number> => {
      const server = createServer((request, response) => {
        response.statusCode = request.url === '/api/v1/contracts' ? 200 : 404;
        response.end('{"items":[]}');
      });
      await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
      servers.push(server);
      return (server.address() as AddressInfo).port;
    };
    const ports = { data: await listening(), control: await listening() };
    cleanups.push(async () => {
      for (const server of servers) {
        await new Promise((resolve) => server.close(resolve));
      }
    });
    fake.set('ports', JSON.stringify({ '7700/tcp': ports.data, '7790/tcp': ports.control }));
    fake.set('container-log', '{"msg":"this node is ready"}\n');
    return ports;
  }

  it('is the container docker was asked to run, read from the start of its log where it said it was ready before the kit read, found on the ports docker published, and removed when stopped', async () => {
    const fake = fakeDirectory();
    const ports = await published(fake);
    const node = await OstrelNode.start({
      environment: { OSTREL_IMAGE: 'ostrel:0.1.0' },
      docker: fake.docker,
    });
    expect(node.source).toEqual({
      kind: 'image',
      reference: 'ostrel:0.1.0',
      describe: 'OSTREL_IMAGE=ostrel:0.1.0',
    });
    expect(node.endpoint).toBe(`http://127.0.0.1:${String(ports.data)}`);
    expect(node.controlUrl).toBe(`http://127.0.0.1:${String(ports.control)}`);
    await node.stop();
    await node.stop();
    const calls = fake.record('docker-calls') as string[][];
    const name = calls[0]?.[3] ?? '';
    expect(name).toMatch(/^ostrel-testkit-[0-9a-f]{12}$/u);
    expect(calls).toEqual([
      containerRunArguments('ostrel:0.1.0', name),
      ['logs', '--follow', name],
      ['port', name, '7700/tcp'],
      ['port', name, '7790/tcp'],
      ['rm', '--force', name],
    ]);
  });

  it('is reached on the host docker is on, with its ports published there, where the environment names one', async () => {
    const fake = fakeDirectory();
    const ports = await published(fake);
    const node = await OstrelNode.start({
      environment: { OSTREL_IMAGE: 'ostrel:0.1.0', TESTCONTAINERS_HOST_OVERRIDE: 'localhost' },
      docker: fake.docker,
    });
    cleanups.push(() => node.stop());
    expect(node.endpoint).toBe(`http://localhost:${String(ports.data)}`);
    expect(node.controlUrl).toBe(`http://localhost:${String(ports.control)}`);
    const run = (fake.record('docker-calls') as string[][])[0] ?? [];
    expect(run).toEqual(containerRunArguments('ostrel:0.1.0', run[3] ?? '', '0.0.0.0'));
  });

  it('is not started where DOCKER_HOST is not an address, before docker is asked anything', async () => {
    const fake = fakeDirectory();
    await expect(
      OstrelNode.start({
        environment: { OSTREL_IMAGE: 'ostrel:0.1.0', DOCKER_HOST: 'not an address' },
        docker: fake.docker,
      }),
    ).rejects.toThrow(
      'the node could not be started from OSTREL_IMAGE=ostrel:0.1.0: DOCKER_HOST is not an address: `not an address`',
    );
    expect(existsSync(`${fake.directory}/docker-calls`)).toBe(false);
  });

  it('is not taken as reached until each published port answers, though the ports accept a connection from the start', async () => {
    const fake = fakeDirectory();
    const forwarded = { data: 0, control: 0 };
    const unanswered = 3;
    const servers: ReturnType<typeof createSocketServer>[] = [];
    const forwarder = async (count: 'data' | 'control'): Promise<number> => {
      const server = createSocketServer((socket) => {
        forwarded[count] += 1;
        socket.on('error', () => undefined);
        socket.resume();
        if (forwarded[count] <= unanswered) {
          socket.end();
          return;
        }
        socket.once('data', () => {
          socket.end('HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n');
        });
      });
      await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
      servers.push(server);
      return (server.address() as AddressInfo).port;
    };
    const ports = { data: await forwarder('data'), control: await forwarder('control') };
    cleanups.push(async () => {
      for (const server of servers) {
        await new Promise((resolve) => server.close(resolve));
      }
    });
    fake.set('ports', JSON.stringify({ '7700/tcp': ports.data, '7790/tcp': ports.control }));
    fake.set('container-log', '{"msg":"this node is ready"}\n');
    const node = await OstrelNode.start({
      environment: { OSTREL_IMAGE: 'ostrel:0.1.0' },
      docker: fake.docker,
    });
    cleanups.push(() => node.stop());
    expect(forwarded).toEqual({ data: unanswered + 1, control: unanswered + 1 });
  });

  it('runs the docker on the path where none is given', async () => {
    const fake = fakeDirectory();
    await published(fake);
    vi.stubEnv('PATH', `${fake.directory}:${process.env['PATH'] ?? ''}`);
    cleanups.push(() => {
      vi.unstubAllEnvs();
    });
    const node = await OstrelNode.start({ environment: { OSTREL_IMAGE: 'ostrel:0.1.0' } });
    await node.stop();
    expect((fake.record('docker-calls') as string[][])[0]?.[0]).toBe('run');
  });

  it('is not started where docker cannot run the image, and says what docker said', async () => {
    const fake = fakeDirectory();
    fake.set('run-fails', '');
    await expect(
      OstrelNode.start({ environment: { OSTREL_IMAGE: 'nope:1' }, docker: fake.docker }),
    ).rejects.toThrow(
      /the node could not be started from OSTREL_IMAGE=nope:1: [^]*pull access denied/u,
    );
  });

  it('is not started where docker is not there', async () => {
    await expect(
      OstrelNode.start({
        environment: { OSTREL_IMAGE: 'nope:1' },
        docker: '/nonexistent/docker',
      }),
    ).rejects.toThrow(/the node could not be started from OSTREL_IMAGE=nope:1: .*ENOENT/u);
  });

  it('is not taken as ready where its control port answers and its log has not said it is ready', async () => {
    const fake = fakeDirectory();
    const ports = await published(fake);
    for (const port of [ports.data, ports.control]) {
      expect((await fetch(`http://127.0.0.1:${String(port)}/api/v1/contracts`)).status).toBe(200);
    }
    fake.set('container-log', `{"msg":"this node bound a port"}\n{"msg":"${ANSWERED}"}\n`);
    const answered = untilTheKitHasRead(ANSWERED);
    const outcome = await startedUntilTheBoundRunsOut(
      { environment: { OSTREL_IMAGE: 'ostrel:0.1.0' }, docker: fake.docker, readyWithinMs: 400 },
      new ManualDeadline(),
      answered,
    ).then(
      async (node) => {
        await node.stop();
        return 'started';
      },
      (error: unknown) => (error as Error).message,
    );
    expect(outcome).toBe(
      'the node could not be started from OSTREL_IMAGE=ostrel:0.1.0: it did not say it was ready within 400 ms',
    );
    const calls = fake.record('docker-calls') as string[][];
    expect(calls.at(-1)).toEqual(['rm', '--force', calls[0]?.[3]]);
  });

  it('is not started where its log ends before it says it is ready, and says what it said', async () => {
    const fake = fakeDirectory();
    await published(fake);
    fake.set('container-log', 'boom: the node cannot start\n');
    fake.set('container-ended', '');
    await expect(
      OstrelNode.start({ environment: { OSTREL_IMAGE: 'ostrel:0.1.0' }, docker: fake.docker }),
    ).rejects.toThrow(
      new NodeStartError(
        'the node could not be started from OSTREL_IMAGE=ostrel:0.1.0: its log ended before it said it was ready: boom: the node cannot start',
      ),
    );
  });

  it('is removed again where it never says it is ready', async () => {
    const fake = fakeDirectory();
    fake.set('ports', JSON.stringify({ '7700/tcp': 1, '7790/tcp': 1 }));
    fake.set('container-log', '');
    await expect(
      startedUntilTheBoundRunsOut(
        { environment: { OSTREL_IMAGE: 'ostrel:0.1.0' }, docker: fake.docker, readyWithinMs: 300 },
        new ManualDeadline(),
      ),
    ).rejects.toThrow(/it did not say it was ready within 300 ms/u);
    const calls = fake.record('docker-calls') as string[][];
    expect(calls.at(-1)).toEqual(['rm', '--force', calls[0]?.[3]]);
  });
});
