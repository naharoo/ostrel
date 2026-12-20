/** Draws a wait, in milliseconds, at or below the window it is given. */
export type Draw = (windowMs: number) => number;

const FIRST_WINDOW_MS = 100;
const MAX_WINDOW_MS = 10_000;

/**
 * The wait before the stream a caller opens after a failed one: full jitter over a window that doubles with
 * every consecutive failure, up to a bound.
 */
export class ReconnectBackoff {
  readonly #draw: Draw;

  constructor(draw: Draw) {
    this.#draw = draw;
  }

  /** Every wait in its window with the same probability. */
  static uniform(): ReconnectBackoff {
    return new ReconnectBackoff((window) => Math.floor(Math.random() * (window + 1)));
  }

  /** The wait after `failures` consecutive failures of one call's streams, bounded by the window. */
  after(failures: number): number {
    if (!Number.isInteger(failures) || failures < 1) {
      throw new RangeError(`a wait follows at least one failure, not ${String(failures)}`);
    }
    const window = Math.min(FIRST_WINDOW_MS * 2 ** Math.min(failures - 1, 30), MAX_WINDOW_MS);
    return Math.max(0, Math.min(this.#draw(window), window));
  }
}
