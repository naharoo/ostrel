import { afterEach } from 'vitest';

import { ReconnectBackoff } from '../backoff.js';
import { Bounds } from '../bounds.js';
import { ConnectFailed, Connection } from '../wire/connection.js';
import { Gateway, type Tokens } from '../wire/gateway.js';
import { Pool, type Dialer } from '../wire/pool.js';
import { AccessToken } from '../token.js';
import { ManualTime } from './manual-time.js';
import { CoalescingRelay } from './coalescing-relay.js';
import { ScriptedPeer } from './scripted-peer.js';

export const cleanups: (() => Promise<void> | void)[] = [];

/** Runs what a test of this rig set up, once the test is over; call it where the test file begins. */
export function cleanAfterEach(): void {
  afterEach(async () => {
    for (const cleanup of cleanups.splice(0).reverse()) {
      await cleanup();
    }
  });
}

export class FakeTokens implements Tokens {
  renewals = 0;
  held = 'token-1';
  failure: Error | undefined;

  token(): Promise<AccessToken> {
    return this.failure === undefined
      ? Promise.resolve(new AccessToken(this.held))
      : Promise.reject(this.failure);
  }

  renew(): void {
    this.renewals += 1;
    this.held = `token-${String(this.renewals + 1)}`;
  }
}

export interface Rig {
  readonly gateway: Gateway;
  readonly peer: ScriptedPeer;
  readonly manual: ManualTime;
  readonly tokens: FakeTokens;
  readonly dialed: { count: number };
  /** Present where the rig was asked to relay the peer's bytes through a relay that can coalesce them. */
  readonly relay: CoalescingRelay | undefined;
  /** Makes the next `count` dials fail as a connection that cannot be made. */
  failDials(count: number): void;
}

function dialerTo(
  port: number,
  dialed: { count: number },
  gate?: Promise<void>,
  closed = false,
  failures: { remaining: number } = { remaining: 0 },
): Dialer {
  return {
    async dial(signal) {
      dialed.count += 1;
      await gate;
      if (failures.remaining > 0) {
        failures.remaining -= 1;
        throw new ConnectFailed('the node could not be reached');
      }
      const connection = await Connection.open({ host: '127.0.0.1', port, signal });
      cleanups.push(() => {
        connection.close();
      });
      if (closed) {
        connection.close();
      }
      return connection;
    },
  };
}

export async function rig(
  options: {
    gate?: Promise<void>;
    attemptMs?: number;
    closed?: boolean;
    relayed?: boolean;
  } = {},
): Promise<Rig> {
  const peer = await ScriptedPeer.start();
  cleanups.push(() => peer.stop());
  const relay = options.relayed === true ? await CoalescingRelay.start(peer.port) : undefined;
  if (relay !== undefined) {
    cleanups.push(() => relay.stop());
  }
  const manual = new ManualTime();
  const tokens = new FakeTokens();
  const dialed = { count: 0 };
  const failures = { remaining: 0 };
  const bounds = { ...Bounds.DEFAULT, attemptMs: options.attemptMs ?? Bounds.DEFAULT.attemptMs };
  const pool = new Pool(
    dialerTo(relay?.port ?? peer.port, dialed, options.gate, options.closed, failures),
    manual.time(),
    bounds.connectMs,
  );
  return {
    gateway: new Gateway({
      pool,
      tokens,
      time: manual.time(),
      bounds,
      backoff: new ReconnectBackoff((window) => window),
      sdk: 'ostrel-ts/0.1.0',
    }),
    peer,
    manual,
    tokens,
    dialed,
    relay,
    failDials(count) {
      failures.remaining = count;
    },
  };
}
