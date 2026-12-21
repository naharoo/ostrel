/** How long a client waits for a node, and the largest message it takes from one. */
export interface Bounds {
  /** How long one attempt to connect to a node may take. */
  readonly connectMs: number;
  /** How long one attempt to open a stream, to begin an Invoke, a Cancel or a GetCall may take. */
  readonly attemptMs: number;
  /** How long the first attempt to open a Responder's Session may take. */
  readonly sessionOpenStartMs: number;
  /** The longest an attempt to open a Session waits, whatever the attempts before it. */
  readonly sessionOpenCapMs: number;
  /** The largest message the client decodes from a node. */
  readonly maxDecodingMessageBytes: number;
}

export class BoundsError extends Error {
  override readonly name = 'BoundsError';
}

export const Bounds = {
  DEFAULT: {
    connectMs: 10_000,
    attemptMs: 10_000,
    sessionOpenStartMs: 2_000,
    sessionOpenCapMs: 10_000,
    maxDecodingMessageBytes: 32 * 1024 * 1024,
  } satisfies Bounds,

  /** Throws {@link BoundsError} when the bounds cannot hold. */
  check(bounds: Bounds): void {
    const waits: readonly (readonly [string, number])[] = [
      ['connect', bounds.connectMs],
      ['attempt', bounds.attemptMs],
      ['session opening start', bounds.sessionOpenStartMs],
      ['session opening cap', bounds.sessionOpenCapMs],
      ['decoding limit', bounds.maxDecodingMessageBytes],
    ];
    for (const [bound, wait] of waits) {
      if (wait === 0) {
        throw new BoundsError(
          `the ${bound} bound is nothing: a client would give up before it began`,
        );
      }
    }
    if (bounds.sessionOpenStartMs > bounds.sessionOpenCapMs) {
      throw new BoundsError(
        `the first attempt to open a Session may wait ${String(bounds.sessionOpenStartMs)} ms, longer than the ${String(bounds.sessionOpenCapMs)} ms no attempt waits more than`,
      );
    }
  },
} as const;
