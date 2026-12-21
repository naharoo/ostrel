import type { Deadline } from '../output.js';

interface Armed {
  readonly ms: number;
  readonly elapsed: () => void;
  live: boolean;
}

/** A deadline a test elapses: nothing runs out until the test says that the time is up. */
export class ManualDeadline implements Deadline {
  readonly #armed: Armed[] = [];
  readonly #waiting: (() => void)[] = [];

  after(ms: number, elapsed: () => void): () => void {
    const entry: Armed = { ms, elapsed, live: true };
    this.#armed.push(entry);
    for (const wake of this.#waiting.splice(0)) {
      wake();
    }
    return () => {
      entry.live = false;
    };
  }

  /** How many bounds are running: armed, and neither elapsed nor stopped. */
  get running(): number {
    return this.#armed.filter((entry) => entry.live).length;
  }

  /** Resolves once a bound is running, which is the moment a node is being waited on. */
  async armed(): Promise<void> {
    while (this.running === 0) {
      await new Promise<void>((wake) => this.#waiting.push(wake));
    }
  }

  /** The time of every running bound is up. */
  elapse(): void {
    for (const entry of this.#armed) {
      if (entry.live) {
        entry.live = false;
        entry.elapsed();
      }
    }
  }
}
