import { deferred } from '../deferred.js';
import type { Time } from '../time.js';

/** A requested shutdown of the responder, which is requested once. */
export class Shutdown {
  readonly #drainTimeoutMs: number;
  readonly #time: Time;
  readonly #requested = deferred();
  #requestedAtMs: number | undefined;
  readonly #listeners: (() => void)[] = [];

  /** `signal` aborting is the request; none is a responder that is never asked to stop. */
  constructor(signal: AbortSignal | undefined, drainTimeoutMs: number, time: Time) {
    this.#drainTimeoutMs = drainTimeoutMs;
    this.#time = time;
    if (signal?.aborted === true) {
      this.#request();
    } else {
      signal?.addEventListener(
        'abort',
        () => {
          this.#request();
        },
        { once: true },
      );
    }
  }

  #request(): void {
    this.#requestedAtMs = this.#time.now();
    this.#requested.resolve();
    for (const listener of this.#listeners.splice(0)) {
      listener();
    }
  }

  /** When the shutdown was requested, which each registration's drain timeout counts from. */
  get requestedAtMs(): number | undefined {
    return this.#requestedAtMs;
  }

  /**
   * When the responder stops waiting for its handlers, once a shutdown was requested: the drain timeout of the
   * registration that waits longest.
   */
  deadlineMs(): number | undefined {
    return this.#requestedAtMs === undefined
      ? undefined
      : this.#requestedAtMs + this.#drainTimeoutMs;
  }

  /** Completes when the shutdown is requested, at once where it was. */
  requested(): Promise<void> {
    return this.#requested.promise;
  }

  /** Calls `listener` when the shutdown is requested; never where it was already. */
  onRequested(listener: () => void): void {
    if (this.#requestedAtMs === undefined) {
      this.#listeners.push(listener);
    }
  }
}
