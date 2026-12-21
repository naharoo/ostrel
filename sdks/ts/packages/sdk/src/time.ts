/** The name of a timer, as a time source is told it. */
export class Wait {
  readonly name: string;

  private constructor(name: string) {
    this.name = name;
  }

  static named(name: string): Wait {
    return new Wait(name);
  }
}

/** The names of the SDK's timers. */
export const waits = {
  tokenRequest: Wait.named('sdk-token-request'),
  keepaliveSilence: Wait.named('sdk-keepalive-silence'),
  detachGrace: Wait.named('sdk-detach-grace'),
  callDeadline: Wait.named('sdk-call-deadline'),
  resubmissionWindow: Wait.named('sdk-resubmission-window'),
  resubmissionBackoff: Wait.named('sdk-resubmission-backoff'),
  rpcAttempt: Wait.named('sdk-rpc-attempt'),
  reattachBackoff: Wait.named('sdk-reattach-backoff'),
  reattachDeadline: Wait.named('sdk-reattach-deadline'),
  reattachAttempt: Wait.named('sdk-reattach-attempt'),
  connect: Wait.named('sdk-connect'),
  authorityReload: Wait.named('sdk-authority-reload'),
  sessionHeartbeat: Wait.named('sdk-session-heartbeat'),
  sessionLease: Wait.named('sdk-session-lease'),
  progress: Wait.named('sdk-session-progress'),
  resultRetry: Wait.named('sdk-session-result-retry'),
  drain: Wait.named('sdk-session-drain'),
  settle: Wait.named('sdk-session-settle'),
  reconnectBackoff: Wait.named('sdk-reconnect-backoff'),
  reconnectDeadline: Wait.named('sdk-reconnect-deadline'),
  handlerDeadline: Wait.named('sdk-handler-deadline'),
  sessionOpen: Wait.named('sdk-session-open'),
  sessionWelcome: Wait.named('sdk-session-welcome'),
} as const;

/** A timer that was given up on because its wait came first. */
export class Elapsed extends Error {
  override readonly name = 'Elapsed';
  readonly wait: Wait;

  constructor(wait: Wait) {
    super(`the wait ${wait.name} ended before what it bounded did`);
    this.wait = wait;
  }
}

/** What a replacement of the runtime's clock says. Moments are milliseconds counted from the start of the source. */
/** Whether the error says a timer was given up on because its wait came first. */
export function isElapsed(error: unknown): error is Elapsed {
  return error instanceof Elapsed;
}

export interface TimeSource {
  now(): number;
  wallMs(): number;
  /** Ends once `now()` has reached `untilMs`; rejects with the signal's reason when the signal aborts first. */
  sleepUntil(wait: Wait, untilMs: number, signal?: AbortSignal): Promise<void>;
}

/** The time every timer of the SDK reads. */
export class Time {
  readonly #source: TimeSource;

  constructor(source: TimeSource) {
    this.#source = source;
  }

  now(): number {
    return this.#source.now();
  }

  wallMs(): number {
    return this.#source.wallMs();
  }

  sleep(wait: Wait, ms: number, signal?: AbortSignal): Promise<void> {
    return this.sleepUntil(wait, this.now() + ms, signal);
  }

  sleepUntil(wait: Wait, untilMs: number, signal?: AbortSignal): Promise<void> {
    return this.#source.sleepUntil(wait, untilMs, signal);
  }

  /** The answer of `work`, or {@link Elapsed} once `limitMs` has passed first, with the signal of `work` aborted. */
  async timeout<T>(
    wait: Wait,
    limitMs: number,
    work: (signal: AbortSignal) => Promise<T>,
  ): Promise<T> {
    const stop = new AbortController();
    const limit = this.sleep(wait, limitMs, stop.signal).then(
      () => {
        throw new Elapsed(wait);
      },
      (error: unknown) => {
        throw error;
      },
    );
    limit.catch(() => undefined);
    try {
      return await Promise.race([work(stop.signal), limit]);
    } finally {
      stop.abort();
    }
  }
}

class RuntimeSource implements TimeSource {
  readonly #origin = performance.now();

  now(): number {
    return performance.now() - this.#origin;
  }

  wallMs(): number {
    return Date.now();
  }

  sleepUntil(_wait: Wait, untilMs: number, signal?: AbortSignal): Promise<void> {
    return new Promise((resolve, reject) => {
      if (signal?.aborted === true) {
        reject(abortReason(signal));
        return;
      }
      const onAbort = (): void => {
        clearTimeout(timer);
        reject(abortReason(signal));
      };
      const timer = setTimeout(
        () => {
          signal?.removeEventListener('abort', onAbort);
          resolve();
        },
        Math.max(0, untilMs - this.now()),
      );
      signal?.addEventListener('abort', onAbort, { once: true });
    });
  }
}

export function abortReason(signal: AbortSignal | undefined): Error {
  const reason: unknown = signal?.reason;
  return reason instanceof Error ? reason : new Error('the wait was aborted');
}

export const RUNTIME_TIME = new Time(new RuntimeSource());
