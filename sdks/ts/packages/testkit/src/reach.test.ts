import { createServer, type Server, type Socket, type AddressInfo } from 'node:net';

import { afterEach, describe, expect, it } from 'vitest';

import { httpAnswer, untilAnswering, type PollClock, type Probe } from './reach.js';

class ManualClock implements PollClock {
  at = 0;
  pauses = 0;
  now(): number {
    return this.at;
  }
  pause(): Promise<void> {
    this.pauses += 1;
    this.at += 25;
    return Promise.resolve();
  }
}

/** Answers `unanswered` times with what it finds, per port, and then answers; a port in `never` does not. */
function probes(unanswered: number, never: number[] = []): { probe: Probe; attempts: string[] } {
  const attempts: string[] = [];
  const probe: Probe = (host, port) => {
    const address = `${host}:${String(port)}`;
    const before = attempts.filter((attempt) => attempt === address).length;
    attempts.push(address);
    return Promise.resolve(
      !never.includes(port) && before >= unanswered ? undefined : `refused ${String(before + 1)}`,
    );
  };
  return { probe, attempts };
}

describe('waiting for published ports to answer', () => {
  it('goes on until each port answers, in turn', async () => {
    const clock = new ManualClock();
    const { probe, attempts } = probes(3);
    await untilAnswering('172.17.0.1', [55000, 55001], probe, clock, 7000);
    expect(attempts).toEqual([
      ...Array<string>(4).fill('172.17.0.1:55000'),
      ...Array<string>(4).fill('172.17.0.1:55001'),
    ]);
    expect(clock.pauses).toBe(6);
  });

  it('fails naming the port that never answered and what its last attempt found', async () => {
    const clock = new ManualClock();
    const { probe } = probes(0, [55001]);
    await expect(untilAnswering('172.17.0.1', [55000, 55001], probe, clock, 7000)).rejects.toThrow(
      'the published port 172.17.0.1:55001 gave no reply within 7000 ms; the last attempt found: refused 281',
    );
  });

  it('gives both ports one bound, so a slow first port leaves the second less time', async () => {
    const clock = new ManualClock();
    const { probe } = probes(100, [55001]);
    await expect(untilAnswering('h', [55000, 55001], probe, clock, 7000)).rejects.toThrow(
      /^the published port h:55001 /u,
    );
    expect([clock.pauses, clock.at]).toEqual([280, 7000]);
  });
});

describe('the probe of a published port', () => {
  const servers: Server[] = [];
  afterEach(async () => {
    for (const server of servers.splice(0)) {
      await new Promise((resolve) => server.close(resolve));
    }
  });

  async function listening(onConnection: (socket: Socket) => void): Promise<number> {
    const server = createServer((socket) => {
      socket.on('error', () => undefined);
      socket.resume();
      onConnection(socket);
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    servers.push(server);
    return (server.address() as AddressInfo).port;
  }

  it('is answered by a status line of any status', async () => {
    const port = await listening((socket) => {
      socket.once('data', () => socket.end('HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n'));
    });
    expect(await httpAnswer('127.0.0.1', port)).toBeUndefined();
  });

  it('is not answered by a port that accepts a connection and closes it without a word', async () => {
    const port = await listening((socket) => {
      socket.end();
    });
    expect(await httpAnswer('127.0.0.1', port)).toBe('the connection was closed without a reply');
  });

  it('is not answered by something that is not HTTP', async () => {
    const port = await listening((socket) => {
      socket.once('data', () => socket.end('SSH-2.0-OpenSSH\r\n'));
    });
    expect(await httpAnswer('127.0.0.1', port)).toBe(
      'answered with something that is not HTTP: SSH-2.0',
    );
  });

  it('is not answered by a port that accepts a connection and never says a word', async () => {
    const port = await listening(() => undefined);
    expect(await httpAnswer('127.0.0.1', port)).toBe('no reply within the attempt');
  });

  it('is not answered by a port that starts a reply and closes it', async () => {
    const port = await listening((socket) => {
      socket.once('data', () => socket.end('HT'));
    });
    expect(await httpAnswer('127.0.0.1', port)).toBe(
      'answered with something that is not HTTP: HT',
    );
  });

  it('is not answered by a port that starts a reply and goes quiet', async () => {
    const port = await listening((socket) => {
      socket.once('data', () => socket.write('HT'));
    });
    expect(await httpAnswer('127.0.0.1', port)).toBe(
      'answered with something that is not HTTP: HT',
    );
  });

  it('is answered by a status line that arrives in two pieces', async () => {
    const port = await listening((socket) => {
      socket.once('data', () => {
        socket.write('HT');
        setImmediate(() => socket.end('TP/1.1 200 OK\r\n\r\n'));
      });
    });
    expect(await httpAnswer('127.0.0.1', port)).toBeUndefined();
  });

  it('is not answered by a host that does not resolve, and says why', async () => {
    expect(await httpAnswer('no-such-host.invalid', 1)).toMatch(/ENOTFOUND|EAI_AGAIN/u);
  });
});
