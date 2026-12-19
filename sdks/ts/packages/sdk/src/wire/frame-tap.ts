const CLIENT_PREFACE = Buffer.from('PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n', 'latin1');
const FRAME_HEADER_BYTES = 9;
const DATA = 0;
const HEADERS = 1;
const RST_STREAM = 3;
const GOAWAY = 7;
const CONTINUATION = 9;

/** The types of the HTTP/2 frames the tap tells apart. */
export const FrameKind = { DATA, HEADERS, CONTINUATION } as const;

type Direction = 'outbound' | 'inbound';
const STREAM_ID_MASK = 0x7fffffff;

export class FrameTapError extends Error {
  override readonly name = 'FrameTapError';
}

export interface GoAway {
  readonly lastStreamId: number;
  readonly errorCode: number;
}

/** Reads the frames of one HTTP/2 connection as they pass, in both directions, without taking part in it. */
export class FrameTap {
  readonly #written = new Set<number>();
  readonly #resets = new Map<number, number>();
  readonly #frames: Record<Direction, Map<number, number[]>> = {
    outbound: new Map(),
    inbound: new Map(),
  };
  readonly #batches = new Map<number, (readonly number[])[]>();
  readonly #dataBytes = new Map<number, number>();
  readonly #dataWaiters: { streamId: number; atLeast: number; resolve: () => void }[] = [];
  #goAway: GoAway | undefined;
  #outbound: Buffer = Buffer.alloc(0);
  #inbound: Buffer = Buffer.alloc(0);
  #prefaceSeen = false;

  /** Whether a HEADERS frame of the stream was handed to the connection, which is earlier than any byte of it leaving. */
  wroteHeaders(streamId: number): boolean {
    return this.#written.has(streamId);
  }

  /** The code of the first RST_STREAM the peer sent for the stream. */
  remoteReset(streamId: number): number | undefined {
    return this.#resets.get(streamId);
  }

  goAway(): GoAway | undefined {
    return this.#goAway;
  }

  /** The types of the frames of the stream that passed in `direction`, in order. */
  framesOf(streamId: number, direction: Direction): readonly number[] {
    return this.#frames[direction].get(streamId) ?? [];
  }

  /** The types of the frames of the stream, one list for each chunk of the connection they arrived in. */
  inboundBatches(streamId: number): readonly (readonly number[])[] {
    return this.#batches.get(streamId) ?? [];
  }

  /** How many bytes of DATA frames of the stream were handed to the connection. */
  dataBytesWritten(streamId: number): number {
    return this.#dataBytes.get(streamId) ?? 0;
  }

  /** Resolves once at least `atLeast` bytes of DATA frames of the stream were handed to the connection. */
  dataWritten(streamId: number, atLeast: number): Promise<void> {
    if (this.dataBytesWritten(streamId) >= atLeast) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      this.#dataWaiters.push({ streamId, atLeast, resolve });
    });
  }

  feedOutbound(chunk: Uint8Array): void {
    this.#outbound = Buffer.concat([this.#outbound, chunk]);
    if (!this.#prefaceSeen) {
      const seen = Math.min(this.#outbound.length, CLIENT_PREFACE.length);
      if (!this.#outbound.subarray(0, seen).equals(CLIENT_PREFACE.subarray(0, seen))) {
        throw new FrameTapError('the connection does not begin with the HTTP/2 client preface');
      }
      if (this.#outbound.length < CLIENT_PREFACE.length) {
        return;
      }
      this.#outbound = this.#outbound.subarray(CLIENT_PREFACE.length);
      this.#prefaceSeen = true;
    }
    this.#outbound = readFrames(this.#outbound, (type, streamId, payload) => {
      this.#frames.outbound.set(streamId, [...this.framesOf(streamId, 'outbound'), type]);
      if (type === HEADERS) {
        this.#written.add(streamId);
      } else if (type === DATA) {
        this.#dataBytes.set(streamId, this.dataBytesWritten(streamId) + payload.length);
        for (const waiter of this.#dataWaiters.splice(0)) {
          if (this.dataBytesWritten(waiter.streamId) >= waiter.atLeast) {
            waiter.resolve();
          } else {
            this.#dataWaiters.push(waiter);
          }
        }
      }
    });
  }

  feedInbound(chunk: Uint8Array): void {
    this.#inbound = Buffer.concat([this.#inbound, chunk]);
    const chunk_ = new Map<number, readonly number[]>();
    this.#inbound = readFrames(this.#inbound, (type, streamId, payload) => {
      this.#frames.inbound.set(streamId, [...this.framesOf(streamId, 'inbound'), type]);
      chunk_.set(streamId, [...(chunk_.get(streamId) ?? []), type]);
      if (type === RST_STREAM) {
        if (payload.length !== 4) {
          throw new FrameTapError(
            `a RST_STREAM frame carries ${String(payload.length)} bytes, not 4`,
          );
        }
        if (!this.#resets.has(streamId)) {
          this.#resets.set(streamId, payload.readUInt32BE(0));
        }
      } else if (type === GOAWAY) {
        if (payload.length < 8) {
          throw new FrameTapError(
            `a GOAWAY frame carries ${String(payload.length)} bytes, fewer than 8`,
          );
        }
        this.#goAway ??= {
          lastStreamId: payload.readUInt32BE(0) & STREAM_ID_MASK,
          errorCode: payload.readUInt32BE(4),
        };
      }
    });
    for (const [streamId, types] of chunk_) {
      this.#batches.set(streamId, [...this.inboundBatches(streamId), types]);
    }
  }
}

function readFrames(
  buffer: Buffer,
  onFrame: (type: number, streamId: number, payload: Buffer) => void,
): Buffer {
  let rest = buffer;
  while (rest.length >= FRAME_HEADER_BYTES) {
    const length = rest.readUIntBE(0, 3);
    if (rest.length < FRAME_HEADER_BYTES + length) {
      break;
    }
    const type = rest.readUInt8(3);
    const streamId = rest.readUInt32BE(5) & STREAM_ID_MASK;
    onFrame(type, streamId, rest.subarray(FRAME_HEADER_BYTES, FRAME_HEADER_BYTES + length));
    rest = rest.subarray(FRAME_HEADER_BYTES + length);
  }
  return rest;
}
