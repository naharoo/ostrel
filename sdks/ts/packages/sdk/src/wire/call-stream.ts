import { fromBinary } from '@bufbuild/protobuf';

import { deferred } from '../deferred.js';
import { ProtocolViolation, StreamBroken } from '../outcome.js';
import { waits, type Time } from '../time.js';
import {
  InvokeServerFrameSchema,
  type InvokeServerFrame,
} from './gen/ostrel/gateway/v1/gateway_pb.js';
import type { WireStream } from './connection.js';
import { GrpcError, MessageReader, encodeMessage, statusOf } from './grpc.js';

/** How often a gateway carries a keepalive on an open call stream, until the call says another. */
export const DEFAULT_KEEPALIVE_MS = 30_000;
/** How many keepalives in a row may be missed before the stream counts as broken. */
export const MISSED_KEEPALIVES = 3;
/** How long a detaching caller waits for the gateway to close the stream after the detach. */
export const DETACH_GRACE_MS = 5_000;

/** Why a call stream carries nothing more, with no outcome of the call on it. */
export type Ended = { readonly broken: StreamBroken } | { readonly violation: ProtocolViolation };

export class StreamEnded extends Error {
  override readonly name = 'StreamEnded';

  constructor(readonly ended: Ended) {
    super('the call stream carries nothing more');
  }
}

/** Whether the error says a call stream carries nothing more. */
export function isStreamEnded(error: unknown): error is StreamEnded {
  return error instanceof StreamEnded;
}

export interface CallStreamOptions {
  readonly time: Time;
  /** The largest message the stream decodes. */
  readonly limitBytes: number;
  /** The message the caller writes to stop reading the stream, already framed as the stream's client frame. */
  readonly detach: Uint8Array;
  /** Runs once, when the stream is closed. */
  readonly onClosed?: () => void;
}

type Item = { readonly frame: InvokeServerFrame } | { readonly ended: Ended };

/** One `Invoke` or `Attach` stream as a caller reads it: the frames it acts on and the reasons it carries no more. */
export class CallStream {
  readonly #wire: WireStream;
  readonly #options: CallStreamOptions;
  readonly #items: Item[] = [];
  #waiting: ((item: Item) => void) | undefined;
  #ended: Ended | undefined;
  #keepaliveMs = DEFAULT_KEEPALIVE_MS;
  readonly #closed = deferred();

  constructor(wire: WireStream, options: CallStreamOptions) {
    this.#wire = wire;
    this.#options = options;
    void this.#pump();
    void wire.closed.then(() => {
      options.onClosed?.();
      this.#closed.resolve();
    });
  }

  /** Believes the gateway to send a keepalive this often, which the call it accepted says. */
  keepaliveEveryMs(interval: number): void {
    this.#keepaliveMs = interval;
  }

  /** The next frame that is not a keepalive. A stream that carries no more throws {@link StreamEnded}, every time. */
  async next(): Promise<InvokeServerFrame> {
    for (;;) {
      const silenceMs = this.#keepaliveMs * MISSED_KEEPALIVES;
      let item: Item;
      try {
        item = await this.#options.time.timeout(waits.keepaliveSilence, silenceMs, () =>
          this.#take(),
        );
      } catch {
        this.#waiting = undefined;
        this.#wire.cancel();
        throw this.#end({ broken: StreamBroken.silent(silenceMs) });
      }
      if ('ended' in item) {
        throw new StreamEnded(item.ended);
      }
      switch (item.frame.frame.case) {
        case undefined:
          throw this.#end({ violation: ProtocolViolation.emptyFrame() });
        case 'keepalive':
          continue;
        default:
          return item.frame;
      }
    }
  }

  /** Tells the gateway this caller stops waiting and closes the stream, which leaves the call running. */
  async detach(): Promise<void> {
    this.#wire.write(encodeMessage(this.#options.detach));
    try {
      await this.#options.time.timeout(
        waits.detachGrace,
        DETACH_GRACE_MS,
        () => this.#closed.promise,
      );
    } catch {
      this.#wire.cancel();
    }
  }

  /** Writes one client frame of the call, already encoded; settles once the connection took it. */
  write(frame: Uint8Array): Promise<void> {
    return this.#wire.send(encodeMessage(frame));
  }

  /** Closes the stream, which the gateway reads as the caller leaving; no frame says why. */
  abandon(): void {
    this.#wire.cancel();
  }

  #end(ended: Ended): StreamEnded {
    this.#ended ??= ended;
    return new StreamEnded(this.#ended);
  }

  #take(): Promise<Item> {
    const next = this.#items.shift();
    if (next !== undefined) {
      return Promise.resolve(next);
    }
    if (this.#ended !== undefined) {
      return Promise.resolve({ ended: this.#ended });
    }
    return new Promise((resolve) => {
      this.#waiting = resolve;
    });
  }

  #deliver(item: Item): void {
    const waiting = this.#waiting;
    if (waiting === undefined) {
      this.#items.push(item);
    } else {
      this.#waiting = undefined;
      waiting(item);
    }
  }

  async #pump(): Promise<void> {
    const reader = new MessageReader(this.#options.limitBytes);
    let ended: Ended | undefined;
    try {
      for await (const chunk of this.#wire.chunks()) {
        for (const message of reader.push(chunk)) {
          this.#deliver({ frame: decodeFrame(message) });
        }
      }
    } catch (error) {
      ended =
        error instanceof FrameError || error instanceof GrpcError
          ? { broken: StreamBroken.rpc('INTERNAL', error.message) }
          : undefined;
    }
    this.#wire.end();
    const closure = await this.#wire.closed;
    const status = statusOf(closure);
    ended ??=
      status !== undefined && status.code !== 'OK' && !reader.hasPartialMessage()
        ? { broken: StreamBroken.rpc(status.code, status.message) }
        : { broken: StreamBroken.closed() };
    this.#ended ??= ended;
    this.#deliver({ ended: this.#ended });
  }
}

/** A message the stream carried that is no frame, or that the sdk cannot read. */
class FrameError extends Error {
  override readonly name = 'FrameError';
}

function decodeFrame(message: Uint8Array): InvokeServerFrame {
  try {
    return fromBinary(InvokeServerFrameSchema, message);
  } catch (error) {
    throw new FrameError(`a message is no frame: ${(error as Error).message}`);
  }
}
