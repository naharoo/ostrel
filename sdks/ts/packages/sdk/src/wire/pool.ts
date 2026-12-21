import { Elapsed, waits, type Time } from '../time.js';
import { ConnectFailed, type Connection } from './connection.js';

/** Which connection a request went out on, so that a failure gives up that one and not a newer one. */
export type Generation = number;

let nextGeneration = 0;

export interface Dialer {
  /** Makes one connection to the node; the signal aborts the attempt. */
  dial(signal: AbortSignal): Promise<Connection>;
}

export interface Held {
  readonly connection: Connection;
  readonly generation: Generation;
}

/**
 * The connections of the sdk to one node: one shared by the requests, made when the first needs it and remade
 * once it closed or the node is going away, and a fresh pool for the request that must not use the one that failed.
 */
export class Pool {
  readonly #dialer: Dialer;
  readonly #time: Time;
  readonly #connectMs: number;
  #held: Held | undefined;
  #dialing: Promise<Held> | undefined;

  constructor(dialer: Dialer, time: Time, connectMs: number) {
    this.#dialer = dialer;
    this.#time = time;
    this.#connectMs = connectMs;
  }

  /** The shared connection. Requests that start together wait for one dial and take its failure together. */
  connection(): Promise<Held> {
    if (this.#held?.connection.isUsable === true) {
      return Promise.resolve(this.#held);
    }
    this.#dialing ??= this.#dial().finally(() => {
      this.#dialing = undefined;
    });
    return this.#dialing;
  }

  /**
   * Gives up the shared connection when `failed` is it, or when nothing says which one failed. A connection made
   * since `failed` was used is not the one that failed and is kept.
   */
  giveUp(failed: Generation | undefined): void {
    if (failed === undefined || this.#held?.generation === failed) {
      this.#held = undefined;
    }
  }

  /** A pool to the same node whose connection is its own. */
  fresh(): Pool {
    return new Pool(this.#dialer, this.#time, this.#connectMs);
  }

  async #dial(): Promise<Held> {
    try {
      const connection = await this.#time.timeout(waits.connect, this.#connectMs, (signal) =>
        this.#dialer.dial(signal),
      );
      const held = { connection, generation: nextGeneration++ };
      this.#held = held;
      return held;
    } catch (error) {
      if (error instanceof Elapsed) {
        throw new ConnectFailed('the node did not answer within the bound of a connection attempt');
      }
      throw error;
    }
  }
}
