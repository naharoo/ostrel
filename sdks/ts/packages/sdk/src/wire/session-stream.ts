import { fromBinary, toBinary } from '@bufbuild/protobuf';

import type { Bounds } from '../bounds.js';
import { Elapsed, waits, type Time } from '../time.js';
import type { AccessToken, TokenError } from '../token.js';
import {
  ConnectFailed,
  ConnectionUnavailable,
  type StreamClosure,
  type WireStream,
} from './connection.js';
import { RpcFailed, type Tokens } from './gateway.js';
import {
  SessionClientFrameSchema,
  SessionServerFrameSchema,
  type SessionClientFrame,
  type SessionServerFrame,
} from './gen/ostrel/gateway/v1/gateway_pb.js';
import { MessageReader, encodeMessage, statusOf, type RpcCode } from './grpc.js';
import type { Held, Pool } from './pool.js';

const SESSION_PATH = '/ostrel.gateway.v1.Gateway/Session';
const HTTP_OK = 200;
const HEADER_VALUE = /^[\x21-\x7e]+$/u;

/** How many frames the connection may hold unwritten before the node is taken to have stopped reading. */
export const OUTGOING_FRAMES = 1024;

/** Why a Session stopped carrying frames. */
export type SessionBroken =
  | { readonly kind: 'rpc'; readonly code: RpcCode; readonly message: string }
  | { readonly kind: 'closed' }
  | { readonly kind: 'stalled' };

/** The Session carries no more frames. */
export class SessionEnd extends Error {
  override readonly name = 'SessionEnd';

  constructor(readonly broken: SessionBroken) {
    super(describeBroken(broken));
  }
}

function describeBroken(broken: SessionBroken): string {
  switch (broken.kind) {
    case 'rpc':
      return `the node ended the session ${broken.code}: ${broken.message}`;
    case 'closed':
      return 'the node closed the session';
    case 'stalled':
      return 'the node stopped reading the session';
  }
}

/** What opening a Session needs of the client. */
export interface SessionLink {
  readonly pool: Pool;
  readonly tokens: Tokens;
  readonly time: Time;
  readonly bounds: Bounds;
  /** What every rpc names itself with in its `ostrel-sdk` metadata. */
  readonly sdk: string;
}

/** The stream of the rpc as a Session reads and writes it, which a {@link WireStream} is. */
export interface SessionWire {
  write(bytes: Uint8Array, flushed?: () => void): void;
  end(): void;
  cancel(): void;
  chunks(): AsyncIterable<Buffer>;
  readonly closed: Promise<StreamClosure>;
}

type Item = { readonly frame: SessionServerFrame } | { readonly ended: SessionBroken };

/**
 * One open `Session` as a responder reads and writes it. Frames the node sent are handed out before the end of the
 * stream is, whatever it ended with: a node may write its last frame and its status in one go, and the status says
 * how the stream ended, not that the frame never came.
 */
export class SessionStream {
  readonly #wire: SessionWire;
  readonly #limitBytes: number;
  readonly #items: Item[] = [];
  #waiting: ((item: Item) => void) | undefined;
  #ended: SessionBroken | undefined;
  #pending = 0;
  #closed = false;
  readonly #roomWaiters: (() => void)[] = [];

  constructor(wire: SessionWire, limitBytes: number) {
    this.#wire = wire;
    this.#limitBytes = limitBytes;
    void this.#pump();
    void wire.closed.then(() => {
      this.#closed = true;
      this.#wakeRoomWaiters();
    });
  }

  /** The next frame; a stream that carries no more throws {@link SessionEnd}, every time. */
  async next(): Promise<SessionServerFrame> {
    const item = await this.#take();
    if ('ended' in item) {
      throw new SessionEnd(item.ended);
    }
    return item.frame;
  }

  /** Writes a frame without waiting: a node that stopped reading is left, which is {@link SessionEnd} `stalled`. */
  send(frame: SessionClientFrame): void {
    if (this.#closed) {
      throw new SessionEnd({ kind: 'closed' });
    }
    if (this.#pending >= OUTGOING_FRAMES) {
      throw new SessionEnd({ kind: 'stalled' });
    }
    this.#pending += 1;
    this.#wire.write(encodeMessage(toBinary(SessionClientFrameSchema, frame)), () => {
      this.#pending -= 1;
      this.#wakeRoomWaiters();
    });
  }

  /** How many frames of a stream may be written now without crowding out the results, heartbeats and grants. */
  roomForStreams(): number {
    return Math.max(0, OUTGOING_FRAMES - this.#pending - this.#reserved());
  }

  #reserved(): number {
    return Math.floor(OUTGOING_FRAMES / 8);
  }

  /** Completes once the connection has taken enough for more stream frames to be written. */
  moreRoom(): Promise<void> {
    if (this.roomForStreams() > 0) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      this.#roomWaiters.push(resolve);
    });
  }

  #wakeRoomWaiters(): void {
    if (this.roomForStreams() === 0 && !this.#closed) {
      return;
    }
    for (const waiter of this.#roomWaiters.splice(0)) {
      waiter();
    }
  }

  /** Ends what the responder writes. */
  finish(): void {
    this.#wire.end();
  }

  /** Gives the stream up: the node is told it is cancelled. */
  cancel(): void {
    this.#wire.cancel();
  }

  /**
   * Why the stream ended, which a write that found it closed asks for: the status the node ended it with is
   * read behind the frames the responder had not read, and a stream that ended with no status is a closed one.
   */
  async endedBy(): Promise<SessionBroken> {
    await this.#wire.closed;
    for (;;) {
      const item = this.#items.shift();
      if (item === undefined) {
        break;
      }
      if ('ended' in item) {
        return item.ended;
      }
    }
    return this.#ended ?? { kind: 'closed' };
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
    const reader = new MessageReader(this.#limitBytes);
    let ended: SessionBroken | undefined;
    try {
      for await (const chunk of this.#wire.chunks()) {
        for (const message of reader.push(chunk)) {
          this.#deliver({ frame: fromBinary(SessionServerFrameSchema, message) });
        }
      }
    } catch (error) {
      ended = { kind: 'rpc', code: 'INTERNAL', message: (error as Error).message };
      this.#wire.cancel();
    }
    this.#wire.end();
    const closure = await this.#wire.closed;
    const status = statusOf(closure);
    ended ??=
      status !== undefined && status.code !== 'OK' && !reader.hasPartialMessage()
        ? { kind: 'rpc', code: status.code, message: status.message }
        : { kind: 'closed' };
    this.#ended ??= ended;
    this.#deliver({ ended: this.#ended });
  }
}

function refusedBy(closure: StreamClosure): RpcFailed {
  const status = statusOf(closure);
  return RpcFailed.refused(
    status?.code ?? 'UNAVAILABLE',
    status?.message ?? 'the connection ended before the node answered',
    closure.neverWritten,
  );
}

async function openOnce(
  link: SessionLink,
  held: Held,
  token: AccessToken,
  capabilities: string,
  hello: SessionClientFrame,
  signal: AbortSignal,
): Promise<SessionStream> {
  if (!HEADER_VALUE.test(token.expose())) {
    throw RpcFailed.refused('INVALID_ARGUMENT', 'the access token is no metadata value', false);
  }
  let wire: WireStream;
  try {
    wire = held.connection.request(SESSION_PATH, {
      authorization: `Bearer ${token.expose()}`,
      'ostrel-sdk': link.sdk,
      'ostrel-capabilities': capabilities,
    });
  } catch (error) {
    throw RpcFailed.fromConnect(error as ConnectionUnavailable);
  }
  const abandon = (): void => {
    wire.cancel();
  };
  signal.addEventListener('abort', abandon, { once: true });
  wire.write(encodeMessage(toBinary(SessionClientFrameSchema, hello)));
  const head = await wire.responded;
  if (
    head === undefined ||
    (head.grpcStatus !== undefined && head.grpcStatus !== 0) ||
    head.httpStatus !== HTTP_OK
  ) {
    wire.discard();
    throw refusedBy(await wire.closed);
  }
  signal.removeEventListener('abort', abandon);
  return new SessionStream(wire, link.bounds.maxDecodingMessageBytes);
}

/**
 * Opens the `Session` of a responder with its `Hello`, which a node reads before it answers the rpc. It is given up
 * when no node answers within `boundMs`, and a token the node refused is renewed once.
 */
export async function openSession(
  link: SessionLink,
  hello: SessionClientFrame,
  capabilities: string,
  boundMs: number,
): Promise<SessionStream> {
  let renewed = false;
  for (;;) {
    let token: AccessToken;
    try {
      token = await link.tokens.token();
    } catch (error) {
      throw RpcFailed.noToken(error as TokenError);
    }
    let held: Held;
    try {
      held = await link.pool.connection();
    } catch (error) {
      throw RpcFailed.fromConnect(error as ConnectFailed);
    }
    try {
      return await link.time.timeout(waits.sessionOpen, boundMs, (signal) =>
        openOnce(link, held, token, capabilities, hello, signal),
      );
    } catch (error) {
      if (error instanceof Elapsed) {
        link.pool.giveUp(held.generation);
        throw RpcFailed.noNodeAnswered();
      }
      if (error instanceof RpcFailed && error.code === 'UNAUTHENTICATED' && !renewed) {
        renewed = true;
        link.tokens.renew();
        continue;
      }
      throw error;
    }
  }
}
