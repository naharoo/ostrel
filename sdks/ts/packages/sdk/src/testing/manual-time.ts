import { abortReason, Time, type TimeSource, type Wait } from '../time.js';

interface Sleeper {
  readonly wait: Wait;
  readonly untilMs: number;
  readonly wake: () => void;
}

const WALL_START_MS = 1_700_000_000_000;

/** A clock a test moves by hand. It counts as asleep only the sleepers that began, were not yet reached and not aborted. */
export class ManualTime implements TimeSource {
  #now = 0;
  #wallOffset = WALL_START_MS;
  readonly #asleep = new Set<Sleeper>();
  readonly #started = new Map<Wait, number>();
  #watchers: (() => void)[] = [];

  time(): Time {
    return new Time(this);
  }

  now(): number {
    return this.#now;
  }

  wallMs(): number {
    return this.#wallOffset + this.#now;
  }

  /** Sets the wall reading to `ms` now; it moves with the clock from there. */
  setWall(ms: number): void {
    this.#wallOffset = ms - this.#now;
  }

  sleepUntil(wait: Wait, untilMs: number, signal?: AbortSignal): Promise<void> {
    this.#started.set(wait, (this.#started.get(wait) ?? 0) + 1);
    if (signal?.aborted === true) {
      return Promise.reject(abortReason(signal));
    }
    if (untilMs <= this.#now) {
      return Promise.resolve();
    }
    return new Promise((resolve, reject) => {
      const sleeper: Sleeper = {
        wait,
        untilMs,
        wake: () => {
          signal?.removeEventListener('abort', onAbort);
          resolve();
        },
      };
      const onAbort = (): void => {
        this.#asleep.delete(sleeper);
        reject(abortReason(signal));
        this.#changed();
      };
      signal?.addEventListener('abort', onAbort, { once: true });
      this.#asleep.add(sleeper);
      this.#changed();
    });
  }

  /** Moves the clock ahead by `ms` and wakes every sleeper it reaches. */
  advance(ms: number): void {
    this.#now += ms;
    const reached = [...this.#asleep].filter((sleeper) => sleeper.untilMs <= this.#now);
    for (const sleeper of reached) {
      this.#asleep.delete(sleeper);
    }
    for (const sleeper of reached) {
      sleeper.wake();
    }
    this.#changed();
  }

  /** How many sleepers of `wait` are asleep: begun, not yet reached by the clock, not aborted. */
  asleep(wait: Wait): number {
    return [...this.#asleep].filter((sleeper) => sleeper.wait === wait).length;
  }

  /** How many sleeps of `wait` ever began, a zero one that ended at once included. */
  started(wait: Wait): number {
    return this.#started.get(wait) ?? 0;
  }

  /** The moments the sleepers of `wait` that are asleep end at, earliest first. */
  due(wait: Wait): number[] {
    return [...this.#asleep]
      .filter((sleeper) => sleeper.wait === wait)
      .map((sleeper) => sleeper.untilMs)
      .sort((a, b) => a - b);
  }

  /** Completes once exactly `count` sleepers of `wait` are asleep. */
  untilAsleep(wait: Wait, count: number): Promise<void> {
    return this.#until(() => this.asleep(wait) === count);
  }

  /** Completes once the sleepers of `wait` that are asleep end exactly at `moments`, earliest first. */
  untilDue(wait: Wait, moments: readonly number[]): Promise<void> {
    return this.#until(() => {
      const due = this.due(wait);
      return (
        due.length === moments.length && due.every((moment, index) => moment === moments[index])
      );
    });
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
