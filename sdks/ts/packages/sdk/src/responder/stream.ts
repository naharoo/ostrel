import { Credit } from './stream-credit.js';
import type { Stop } from './ctx.js';
import type { Log } from './log.js';
import type { RawIncoming, RawSender } from './serving.js';
import type { StreamStart } from './stream-start.js';
import { IncomingError, SendError } from './stream-errors.js';

/** A frame the Session owes the node for a streaming attempt. */
export type Outbound =
  | { readonly kind: 'item'; readonly seq: number; readonly payload: Uint8Array }
  | { readonly kind: 'credits'; readonly items: number; readonly bytes: number };

/**
 * What the handler of a streaming attempt and the Session share: the items each side owes the other and the credit
 * that lets them go.
 */
export class Port {
  readonly #start: StreamStart;
  readonly #stop: Stop;
  readonly #wake: () => void;
  readonly #log: Log;
  readonly #credit: Credit;
  #nextSeq = 1;
  readonly #outbox: { seq: number; payload: Uint8Array }[] = [];
  #pendingItems = 0;
  #pendingBytes = 0;
  readonly #incoming: Uint8Array[];
  #nextIn: number;
  #halfClosed: number | undefined;
  #violation: IncomingError | undefined;
  #finished = false;
  #changed: (() => void)[] = [];

  /**
   * The port of an attempt that `start` describes. `firstItem` is the item the invocation carried; `wake` tells the
   * Session something is due to be written.
   */
  constructor(
    start: StreamStart,
    firstItem: Uint8Array | undefined,
    stop: Stop,
    wake: () => void,
    log: Log,
  ) {
    this.#start = start;
    this.#stop = stop;
    this.#wake = wake;
    this.#log = log;
    this.#credit = new Credit(start.credits, start.creditBytes);
    this.#incoming = firstItem === undefined ? [] : [firstItem];
    this.#nextIn = firstItem === undefined ? 1 : 2;
    stop.onStop(() => {
      this.#notify();
    });
  }

  get #hasUp(): boolean {
    return this.#start.kind !== 'requestStream';
  }

  get #hasDown(): boolean {
    return this.#start.kind !== 'streamRequest';
  }

  #notify(): void {
    const waiting = this.#changed;
    this.#changed = [];
    for (const resume of waiting) {
      resume();
    }
  }

  #untilChanged(): Promise<void> {
    return new Promise((resolve) => {
      this.#changed.push(resolve);
    });
  }

  /** An item the caller sent on `up`. */
  item(seq: number, payload: Uint8Array): void {
    if (!this.#hasUp) {
      this.#log.write('debug', 'an item came for a call that has no channel up');
      return;
    }
    if (this.#violation !== undefined || this.#finished) {
      return;
    }
    if (this.#halfClosed !== undefined) {
      this.#violation = IncomingError.itemAfterHalfClose();
    } else if (seq === this.#nextIn) {
      this.#incoming.push(payload);
      this.#nextIn += 1;
    } else {
      this.#violation = IncomingError.outOfOrder(this.#nextIn, seq);
    }
    this.#notify();
  }

  /** What the caller added to the grant of `down`. */
  credits(items: number, bytes: number): void {
    if (!this.#hasDown) {
      this.#log.write('debug', 'credits came for a call that has no channel down');
      return;
    }
    this.#credit.add(items, bytes);
    this.#notify();
  }

  /** The caller sent nothing more on `up`. */
  halfClose(seq: number): void {
    if (!this.#hasUp) {
      this.#log.write('debug', 'a half-close came for a call that has no channel up');
      return;
    }
    if (this.#violation !== undefined || this.#finished) {
      return;
    }
    if (this.#halfClosed === seq) {
      return;
    }
    if (this.#halfClosed !== undefined) {
      this.#violation = IncomingError.itemAfterHalfClose();
    } else if (seq === this.#nextIn) {
      this.#halfClosed = seq;
    } else {
      this.#violation = IncomingError.outOfOrder(this.#nextIn, seq);
    }
    this.#notify();
  }

  /** At most `room` frames the Session owes the node, in the order they are due: the items, then the grant. */
  takeOutbound(room: number): Outbound[] {
    const due: Outbound[] = [];
    while (due.length < room) {
      const next = this.#outbox.shift();
      if (next === undefined) {
        break;
      }
      due.push({ kind: 'item', ...next });
    }
    if (due.length < room && this.#pendingItems + this.#pendingBytes > 0) {
      due.push({ kind: 'credits', items: this.#pendingItems, bytes: this.#pendingBytes });
      this.#pendingItems = 0;
      this.#pendingBytes = 0;
    }
    return due;
  }

  /** Whether frames wait to be written. */
  hasOutbound(): boolean {
    return this.#outbox.length > 0 || this.#pendingItems + this.#pendingBytes > 0;
  }

  async send(payload: Uint8Array): Promise<void> {
    const length = payload.length;
    for (;;) {
      const why = this.#stop.why;
      if (why !== undefined) {
        throw SendError.stopped(why);
      }
      if (length > this.#start.maxItemBytes) {
        throw SendError.itemTooLarge(length, this.#start.maxItemBytes);
      }
      const limit = this.#start.maxItems;
      if (limit !== undefined && this.#nextSeq > limit) {
        throw SendError.tooManyItems(limit);
      }
      if (this.#credit.tryTake(length)) {
        this.#outbox.push({ seq: this.#nextSeq, payload });
        this.#nextSeq += 1;
        this.#wake();
        return;
      }
      await this.#untilChanged();
    }
  }

  /** The next item, nothing once the caller half-closed and every item was read; throws what ends the items. */
  async #next(): Promise<Uint8Array | undefined> {
    for (;;) {
      if (this.#finished) {
        return undefined;
      }
      const why = this.#stop.why;
      if (why !== undefined) {
        this.#finished = true;
        this.#incoming.length = 0;
        throw IncomingError.stopped(why);
      }
      const item = this.#incoming.shift();
      if (item !== undefined) {
        this.#pendingItems += 1;
        this.#pendingBytes += item.length;
        this.#wake();
        return item;
      }
      if (this.#violation !== undefined) {
        const violation = this.#violation;
        this.#violation = undefined;
        this.#finished = true;
        throw violation;
      }
      if (this.#halfClosed !== undefined) {
        this.#finished = true;
        return undefined;
      }
      await this.#untilChanged();
    }
  }

  readonly incoming: RawIncoming = {
    items: () => {
      const next = (): Promise<Uint8Array | undefined> => this.#next();
      return {
        async *[Symbol.asyncIterator]() {
          for (;;) {
            const item = await next();
            if (item === undefined) {
              return;
            }
            yield item;
          }
        },
      };
    },
  };

  readonly sender: RawSender = {
    send: (payload) => this.send(payload),
  };
}
