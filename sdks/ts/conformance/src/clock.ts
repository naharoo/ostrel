import { Time, type TimeSource, type Wait } from '@naharoo/ostrel-sdk/raw';

/** 2030-01-01T00:00:00Z, where the manual wall clock of a scenario starts: its deadlines are given from there. */
const WALL_START_MS = 1_893_456_000_000;

interface Sleeper {
  readonly name: string;
  readonly untilMs: number;
  /** Ends the sleep, or says it was dropped. */
  readonly settle: (how: 'ended' | 'dropped') => void;
}

function bump(counts: Map<string, number>, name: string): void {
  counts.set(name, (counts.get(name) ?? 0) + 1);
}

function plain(counts: ReadonlyMap<string, number>): Record<string, number> {
  return Object.fromEntries([...counts].filter(([, count]) => count > 0));
}

/** A clock that stands still until it is moved, and counts, per name, the waits that began, are asleep and ended. */
export class DriverClock implements TimeSource {
  #now = 0;
  readonly #asleep = new Set<Sleeper>();
  readonly #woken = new Set<Sleeper>();
  readonly #began = new Map<string, number>();
  readonly #beganSinceAdvance = new Map<string, number>();
  readonly #ended = new Map<string, number>();
  #watchers: (() => void)[] = [];

  time(): Time {
    return new Time(this);
  }

  now(): number {
    return this.#now;
  }

  wallMs(): number {
    return WALL_START_MS + this.#now;
  }

  sleepUntil(wait: Wait, untilMs: number, signal?: AbortSignal): Promise<void> {
    const name = wait.name;
    bump(this.#began, name);
    bump(this.#beganSinceAdvance, name);
    if (signal?.aborted === true) {
      return Promise.reject(reasonOf(signal));
    }
    if (untilMs <= this.#now) {
      bump(this.#ended, name);
      this.#changed();
      return Promise.resolve();
    }
    return new Promise((resolve, reject) => {
      const onAbort = (): void => {
        sleeper.settle('dropped');
        reject(reasonOf(signal));
      };
      const sleeper: Sleeper = {
        name,
        untilMs,
        settle: (how) => {
          signal?.removeEventListener('abort', onAbort);
          this.#asleep.delete(sleeper);
          this.#woken.delete(sleeper);
          if (how === 'ended') {
            bump(this.#ended, name);
            resolve();
          }
          this.#changed();
        },
      };
      signal?.addEventListener('abort', onAbort, { once: true });
      this.#asleep.add(sleeper);
      this.#changed();
    });
  }

  /** Moves the clock, wakes every timer it reaches and answers once each has ended or been dropped. */
  async advance(ms: number): Promise<number> {
    this.#now += ms;
    this.#beganSinceAdvance.clear();
    const reached = [...this.#asleep].filter((sleeper) => sleeper.untilMs <= this.#now);
    for (const sleeper of reached) {
      this.#asleep.delete(sleeper);
      this.#woken.add(sleeper);
    }
    for (const sleeper of reached) {
      sleeper.settle('ended');
    }
    await this.#until(() => this.#woken.size === 0);
    return this.#now;
  }

  /** Answers once `count` timers named `name` are asleep, or `count` began since the last advance and none is asleep. */
  async asleep(name: string, count: number): Promise<{ asleep: number; ended: number }> {
    await this.#until(() => {
      const asleep = this.#asleepCount(name);
      return asleep >= count || (asleep === 0 && (this.#beganSinceAdvance.get(name) ?? 0) >= count);
    });
    return { asleep: this.#asleepCount(name), ended: this.#ended.get(name) ?? 0 };
  }

  /**
   * Answers once `count` timers named `name` have begun in all, however each of them ended.
   *
   * `asleep` answers a question about now — how many are asleep — which a timer that was armed and
   * dropped between two reads can answer either way. This counts what has happened, which only ever
   * grows, so the answer does not depend on when it is asked.
   */
  async begun(name: string, count: number): Promise<{ asleep: number; ended: number }> {
    await this.#until(() => (this.#began.get(name) ?? 0) >= count);
    return { asleep: this.#asleepCount(name), ended: this.#ended.get(name) ?? 0 };
  }

  waits(): {
    asleep: Record<string, number>;
    began: Record<string, number>;
    ended: Record<string, number>;
  } {
    const asleep = new Map<string, number>();
    for (const sleeper of this.#asleep) {
      bump(asleep, sleeper.name);
    }
    return { asleep: plain(asleep), began: plain(this.#began), ended: plain(this.#ended) };
  }

  #asleepCount(name: string): number {
    return [...this.#asleep].filter((sleeper) => sleeper.name === name).length;
  }

  #until(holds: () => boolean): Promise<void> {
    if (holds()) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      const check = (): void => {
        if (holds()) {
          this.#watchers = this.#watchers.filter((watcher) => watcher !== check);
          resolve();
        }
      };
      this.#watchers.push(check);
    });
  }

  #changed(): void {
    for (const watcher of [...this.#watchers]) {
      watcher();
    }
  }
}

function reasonOf(signal: AbortSignal | undefined): Error {
  const reason: unknown = signal?.reason;
  return reason instanceof Error ? reason : new Error('the wait was aborted');
}
