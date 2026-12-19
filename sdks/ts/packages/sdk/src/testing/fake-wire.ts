import { deferred } from '../deferred.js';
import type { StreamClosure } from '../wire/connection.js';
import type { SessionWire } from '../wire/session-stream.js';

export function closure(changes: Partial<StreamClosure> = {}): StreamClosure {
  return {
    neverWritten: false,
    remoteReset: false,
    resetCode: undefined,
    grpcStatus: undefined,
    grpcMessage: undefined,
    httpStatus: 200,
    ...changes,
  };
}

/** A stream a test drives by hand: what the node sends, when it ends, and when what was written is taken by the connection. */
export class FakeWire implements SessionWire {
  readonly written: Uint8Array[] = [];
  readonly #flushes: (() => void)[] = [];
  readonly #chunks: Buffer[] = [];
  readonly #closed = deferred<StreamClosure>();
  #ended = false;
  #asking: (() => void) | undefined;
  finished = false;
  cancelled = false;

  readonly closed = this.#closed.promise;

  write(bytes: Uint8Array, flushed?: () => void): void {
    this.written.push(bytes);
    if (flushed !== undefined) {
      this.#flushes.push(flushed);
    }
  }

  /** The connection takes the oldest `count` frames written and not yet taken. */
  flush(count: number): void {
    for (const flushed of this.#flushes.splice(0, count)) {
      flushed();
    }
  }

  get unflushed(): number {
    return this.#flushes.length;
  }

  end(): void {
    this.finished = true;
  }

  cancel(): void {
    this.cancelled = true;
    this.close(closure({ remoteReset: false, resetCode: 8 }));
  }

  /** The node sends bytes. */
  deliver(bytes: Uint8Array): void {
    this.#chunks.push(Buffer.from(bytes));
    this.#wake();
  }

  /** The stream closes, with what became of it. */
  close(how: StreamClosure): void {
    this.#ended = true;
    this.#wake();
    this.#closed.resolve(how);
  }

  #wake(): void {
    const asking = this.#asking;
    this.#asking = undefined;
    asking?.();
  }

  async *chunks(): AsyncGenerator<Buffer> {
    for (;;) {
      const chunk = this.#chunks.shift();
      if (chunk !== undefined) {
        yield chunk;
        continue;
      }
      if (this.#ended) {
        return;
      }
      await new Promise<void>((resolve) => {
        this.#asking = resolve;
      });
    }
  }
}
