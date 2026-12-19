import { afterEach, describe, expect, it } from 'vitest';

import { deferred, type Deferred } from '../deferred.js';
import { bounded } from '../testing/bounded.js';
import { ManualTime } from '../testing/manual-time.js';
import { ScriptedPeer } from '../testing/scripted-peer.js';
import { waits } from '../time.js';
import { ConnectFailed, Connection } from './connection.js';
import { Pool, type Dialer } from './pool.js';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

async function peer(): Promise<ScriptedPeer> {
  const started = await ScriptedPeer.start();
  cleanups.push(() => started.stop());
  return started;
}

function dialerTo(target: ScriptedPeer): Dialer & { dialed: Connection[] } {
  const dialed: Connection[] = [];
  return {
    dialed,
    async dial(signal) {
      const connection = await Connection.open({ host: '127.0.0.1', port: target.port, signal });
      cleanups.push(() => {
        connection.close();
      });
      dialed.push(connection);
      return connection;
    },
  };
}

const CONNECT_MS = 10_000;

function poolOf(dialer: Dialer, manual = new ManualTime()): { pool: Pool; manual: ManualTime } {
  return { pool: new Pool(dialer, manual.time(), CONNECT_MS), manual };
}

describe('the connection a pool shares', () => {
  it('is made once and given to every request', async () => {
    const target = await peer();
    const dialer = dialerTo(target);
    const { pool } = poolOf(dialer);
    const first = await bounded('the first connection', pool.connection());
    const second = await bounded('the second connection', pool.connection());
    expect(second.connection).toBe(first.connection);
    expect(second.generation).toBe(first.generation);
    expect(dialer.dialed).toHaveLength(1);
  });

  it('is made lazily, not before the first request', async () => {
    const dialer = dialerTo(await peer());
    poolOf(dialer);
    expect(dialer.dialed).toHaveLength(0);
  });

  it('is dialled once for requests that start together', async () => {
    const target = await peer();
    const dialer = dialerTo(target);
    const { pool } = poolOf(dialer);
    const taken = await bounded(
      'the connections',
      Promise.all([pool.connection(), pool.connection(), pool.connection()]),
    );
    expect(new Set(taken.map((t) => t.connection)).size).toBe(1);
    expect(dialer.dialed).toHaveLength(1);
    expect(target.sessionsOpened).toBe(1);
  });

  it('is remade when it closed, under a new generation', async () => {
    const target = await peer();
    const dialer = dialerTo(target);
    const { pool } = poolOf(dialer);
    const first = await bounded('the first connection', pool.connection());
    first.connection.close();
    const second = await bounded('the second connection', pool.connection());
    expect(second.connection).not.toBe(first.connection);
    expect(second.generation).not.toBe(first.generation);
    expect(dialer.dialed).toHaveLength(2);
  });

  it('is remade when the peer is going away, and leaves the request in flight on the old one', async () => {
    const target = await peer();
    const dialer = dialerTo(target);
    const { pool } = poolOf(dialer);
    const first = await bounded('the first connection', pool.connection());
    const stream = first.connection.request('/p.S/M', {});
    stream.write(Buffer.from('x'));
    const arrived = await bounded('the stream to arrive', target.nextStream());
    await bounded('the request to be read', arrived.requestRead);
    target.goAway(arrived.id);
    await bounded('the GOAWAY', first.connection.whenGoingAway());
    const second = await bounded('the second connection', pool.connection());
    expect(second.connection).not.toBe(first.connection);
    arrived.respond(Buffer.alloc(0));
    stream.end();
    expect((await bounded('the stream to close', stream.closed)).grpcStatus).toBe(0);
  });

  it('is kept by a request that finds it broken only when it is the one that broke', async () => {
    const dialer = dialerTo(await peer());
    const { pool } = poolOf(dialer);
    const first = await bounded('the first connection', pool.connection());
    pool.giveUp(first.generation);
    const second = await bounded('the second connection', pool.connection());
    expect(second.connection).not.toBe(first.connection);
    pool.giveUp(first.generation);
    const third = await bounded('the third connection', pool.connection());
    expect(third.connection).toBe(second.connection);
  });

  it('is given up by a request that says nothing of which connection broke', async () => {
    const dialer = dialerTo(await peer());
    const { pool } = poolOf(dialer);
    const first = await bounded('the first connection', pool.connection());
    pool.giveUp(undefined);
    const second = await bounded('the second connection', pool.connection());
    expect(second.connection).not.toBe(first.connection);
  });

  it('is a connection of its own for a pool made fresh', async () => {
    const target = await peer();
    const dialer = dialerTo(target);
    const { pool } = poolOf(dialer);
    const shared = await bounded('the shared connection', pool.connection());
    const own = await bounded('the own connection', pool.fresh().connection());
    expect(own.connection).not.toBe(shared.connection);
    expect(own.generation).not.toBe(shared.generation);
    expect(target.sessionsOpened).toBe(2);
  });
});

describe('a dial that fails', () => {
  function failing(): Dialer & { attempts: number; gate: Deferred<void> } {
    const gate = deferred();
    const dialer = {
      attempts: 0,
      gate,
      async dial(): Promise<Connection> {
        dialer.attempts += 1;
        await gate.promise;
        throw new ConnectFailed('the node at x:1 could not be reached');
      },
    };
    return dialer;
  }

  it('fails every request that waited for it, with the one dial', async () => {
    const dialer = failing();
    const { pool } = poolOf(dialer);
    const waiting = [pool.connection(), pool.connection(), pool.connection()].map((p) =>
      p.catch((error: unknown) => error),
    );
    dialer.gate.resolve();
    const failures = await bounded('the failures', Promise.all(waiting));
    expect(failures).toEqual(
      Array(3).fill(new ConnectFailed('the node at x:1 could not be reached')),
    );
    expect(new Set(failures).size).toBe(1);
    expect(dialer.attempts).toBe(1);
  });

  it('is tried again by a request that starts after it', async () => {
    const dialer = failing();
    dialer.gate.resolve();
    const { pool } = poolOf(dialer);
    await pool.connection().catch(() => undefined);
    await pool.connection().catch(() => undefined);
    expect(dialer.attempts).toBe(2);
  });
});

describe('the bound of a connection attempt', () => {
  function silent(): Dialer & { signals: AbortSignal[] } {
    const dialer = {
      signals: [] as AbortSignal[],
      dial(signal?: AbortSignal): Promise<Connection> {
        if (signal !== undefined) {
          dialer.signals.push(signal);
        }
        return new Promise(() => undefined);
      },
    };
    return dialer;
  }

  it('gives up a dial that is not answered, for every request waiting for it', async () => {
    const dialer = silent();
    const { pool, manual } = poolOf(dialer);
    const waiting = [pool.connection(), pool.connection()].map((p) =>
      p.catch((error: unknown) => error),
    );
    await bounded('the bound to be asleep', manual.untilDue(waits.connect, [CONNECT_MS]));
    manual.advance(CONNECT_MS);
    const failures = await bounded('the failures', Promise.all(waiting));
    expect(failures).toEqual(
      Array(2).fill(
        new ConnectFailed('the node did not answer within the bound of a connection attempt'),
      ),
    );
    expect(dialer.signals).toHaveLength(1);
    expect(dialer.signals[0]?.aborted).toBe(true);
  });

  it('does not give up one tick before the bound', async () => {
    const dialer = silent();
    const { pool, manual } = poolOf(dialer);
    let settled = false;
    const waiting = pool
      .connection()
      .catch(() => undefined)
      .then(() => {
        settled = true;
      });
    await bounded('the bound to be asleep', manual.untilDue(waits.connect, [CONNECT_MS]));
    manual.advance(CONNECT_MS - 1);
    expect(manual.asleep(waits.connect)).toBe(1);
    expect(settled).toBe(false);
    manual.advance(1);
    await bounded('the failure', waiting);
    expect(settled).toBe(true);
  });

  it('puts its timer out once the connection is made', async () => {
    const target = await peer();
    const { pool, manual } = poolOf(dialerTo(target));
    await bounded('the connection', pool.connection());
    expect(manual.started(waits.connect)).toBe(1);
    expect(manual.asleep(waits.connect)).toBe(0);
  });
});
