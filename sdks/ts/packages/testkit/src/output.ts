import type { Readable } from 'node:stream';

/** The lines a stream of text has said so far, complete ones only: a line cut across two chunks is one line once its end arrives. */
export class OutputLines {
  readonly #lines: string[] = [];
  readonly #listeners = new Set<() => void>();
  #partial = '';

  /** Takes in one chunk of the stream, wherever it was cut. */
  feed(chunk: string): void {
    const text = this.#partial + chunk;
    const end = text.lastIndexOf('\n') + 1;
    this.#partial = text.slice(end);
    if (end > 0) {
      this.#lines.push(...text.slice(0, end - 1).split('\n'));
      for (const listener of [...this.#listeners]) {
        listener();
      }
    }
  }

  /** Every line said since the stream began, including those said before anyone listened. */
  get lines(): readonly string[] {
    return this.#lines;
  }

  /** Calls `listener` whenever lines were added; the returned function stops it. */
  onChange(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  }

  /** Reads `stream` into these lines from now on. */
  static of(stream: Readable | null): OutputLines {
    const output = new OutputLines();
    stream?.setEncoding('utf8');
    stream?.on('data', (chunk: string) => {
      output.feed(chunk);
    });
    return output;
  }
}

/** What a bound on a wait runs on: `after` calls `elapsed` once `ms` have passed, and returns what stops it. */
export interface Deadline {
  after(ms: number, elapsed: () => void): () => void;
}

export const realDeadline: Deadline = {
  after: (ms, elapsed) => {
    const timer = setTimeout(elapsed, ms);
    return () => {
      clearTimeout(timer);
    };
  },
};

/**
 * Resolves with what `find` makes of the lines of `outputs` the first time it makes something, including of
 * lines said before this was called, or says why it will not: `ended` came first, or the time is up.
 */
export function untilSaid<T>(
  outputs: readonly OutputLines[],
  find: (lines: readonly string[]) => T | undefined,
  waitingFor: string,
  withinMs: number,
  ended: Promise<string>,
  deadline: Deadline,
): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const stops: (() => void)[] = [];
    const finish = (): void => {
      stopTimer();
      for (const stop of stops) {
        stop();
      }
    };
    const check = (): void => {
      try {
        const found = find(outputs.flatMap((output) => output.lines));
        if (found !== undefined) {
          finish();
          resolve(found);
        }
      } catch (error) {
        finish();
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    };
    const stopTimer = deadline.after(withinMs, () => {
      finish();
      reject(new Error(`it did not say ${waitingFor} within ${String(withinMs)} ms`));
    });
    for (const output of outputs) {
      stops.push(output.onChange(check));
    }
    void ended.then((why) => {
      finish();
      reject(new Error(why));
    });
    check();
  });
}
