import http2 from 'node:http2';
import net from 'node:net';
import tls from 'node:tls';
import { Duplex } from 'node:stream';

import { deferred } from '../deferred.js';
import { FrameTap } from './frame-tap.js';

const REFUSED_STREAM = http2.constants.NGHTTP2_REFUSED_STREAM;

export interface Target {
  readonly host: string;
  readonly port: number;
  /** Present when the node is spoken to over TLS; the authority is a PEM that replaces the system roots. */
  readonly tls?: { readonly authority?: string };
  /** Gives up the opening of the connection, which then fails as {@link ConnectFailed}. */
  readonly signal?: AbortSignal;
}

/** No connection could be made, so nothing was written to a node. */
export class ConnectFailed extends Error {
  override readonly name = 'ConnectFailed';
}

/** A request was refused before it reached the connection, so nothing of it was written to a node. */
export class ConnectionUnavailable extends Error {
  override readonly name = 'ConnectionUnavailable';
}

/** What a response says before its body: the status of a refusal that carries no body. */
export interface ResponseHead {
  readonly grpcStatus: number | undefined;
  readonly grpcMessage: string | undefined;
  readonly httpStatus: number | undefined;
}

export interface StreamClosure {
  /**
   * The request provably reached no node: its HEADERS frame never went to the connection, or the peer reset the
   * stream `REFUSED_STREAM`. Anything else, a GOAWAY and a lost connection included, proves nothing.
   */
  readonly neverWritten: boolean;
  /** The peer sent a RST_STREAM frame for the stream, as opposed to the connection ending the stream locally. */
  readonly remoteReset: boolean;
  readonly resetCode: number | undefined;
  readonly grpcStatus: number | undefined;
  /** The `grpc-message` the node trailed, percent-decoded. */
  readonly grpcMessage: string | undefined;
  readonly httpStatus: number | undefined;
}

/** One HTTP/2 connection of the SDK, which it opened itself and never reopens or retries on. */
export class Connection {
  readonly #session: http2.ClientHttp2Session;
  readonly #tap: FrameTap;
  readonly #goingAway = deferred();
  #isGoingAway = false;
  #isClosed = false;

  private constructor(session: http2.ClientHttp2Session, tap: FrameTap) {
    this.#session = session;
    this.#tap = tap;
    session.on('goaway', () => {
      this.#isGoingAway = true;
      this.#goingAway.resolve();
    });
    session.on('close', () => {
      this.#isClosed = true;
    });
    session.on('error', () => undefined);
  }

  /** Dials the node and completes the HTTP/2 handshake; either failing is {@link ConnectFailed}. */
  static async open(target: Target): Promise<Connection> {
    const address = `${target.host}:${String(target.port)}`;
    const givenUp = (): ConnectFailed =>
      new ConnectFailed(`the connection to ${address} was given up`);
    const socket = await dial(target, address, givenUp);
    const tap = new FrameTap();
    const session = http2.connect(`${target.tls === undefined ? 'http' : 'https'}://${address}`, {
      createConnection: () => tapped(socket, tap),
    });
    await new Promise<void>((resolve, reject) => {
      const fail = (cause?: unknown): void => {
        session.destroy();
        socket.destroy();
        reject(
          target.signal?.aborted === true
            ? givenUp()
            : new ConnectFailed(`the HTTP/2 handshake with ${address} failed`, { cause }),
        );
      };
      session.once('remoteSettings', () => {
        target.signal?.removeEventListener('abort', fail);
        resolve();
      });
      session.once('error', fail);
      session.once('close', () => {
        fail();
      });
      target.signal?.addEventListener('abort', fail, { once: true });
    });
    return new Connection(session, tap);
  }

  /** The frames of the connection, as they passed in both directions. */
  get frames(): FrameTap {
    return this.#tap;
  }

  /** Whether a request can be made on the connection: it is neither closed nor being left by its peer. */
  get isUsable(): boolean {
    return !this.#isClosed && !this.#isGoingAway;
  }

  /** Resolves once the peer sent a GOAWAY. */
  whenGoingAway(): Promise<void> {
    return this.#goingAway.promise;
  }

  /** Opens a stream for a request. Throws {@link ConnectionUnavailable} where the connection cannot take one. */
  request(path: string, headers: Readonly<Record<string, string>>): WireStream {
    if (this.#isClosed) {
      throw new ConnectionUnavailable('the connection is closed');
    }
    if (this.#isGoingAway) {
      throw new ConnectionUnavailable('the connection is going away');
    }
    const abandoning = new AbortController();
    return new WireStream(
      this.#session.request(
        {
          ':method': 'POST',
          ':path': path,
          'content-type': 'application/grpc',
          te: 'trailers',
          ...headers,
        },
        { signal: abandoning.signal },
      ),
      this.#tap,
      abandoning,
    );
  }

  /** Ends the connection and every stream on it at once. */
  close(): void {
    this.#isClosed = true;
    this.#session.destroy();
  }
}

/** One request stream: its bytes go out as written, and what became of it is told once, when it closes. */
export class WireStream {
  readonly closed: Promise<StreamClosure>;
  /** The head of the response, or nothing when the stream closed before any. */
  readonly responded: Promise<ResponseHead | undefined>;
  readonly #raw: http2.ClientHttp2Stream;
  readonly #abandoning: AbortController;

  constructor(raw: http2.ClientHttp2Stream, tap: FrameTap, abandoning: AbortController) {
    this.#raw = raw;
    this.#abandoning = abandoning;
    let grpcStatus: number | undefined;
    let grpcMessage: string | undefined;
    let httpStatus: number | undefined;
    const noteStatus = (headers: http2.IncomingHttpHeaders): void => {
      const status = headers['grpc-status'];
      if (typeof status === 'string') {
        grpcStatus = Number(status);
      }
      const message = headers['grpc-message'];
      if (typeof message === 'string') {
        grpcMessage = decodeGrpcMessage(message);
      }
      const http = headers[':status'];
      if (typeof http === 'number') {
        httpStatus = http;
      }
    };
    raw.on('response', noteStatus);
    raw.on('trailers', noteStatus);
    this.responded = new Promise((resolve) => {
      raw.once('response', () => {
        resolve({ grpcStatus, grpcMessage, httpStatus });
      });
      raw.once('close', () => {
        resolve(undefined);
      });
    });
    raw.on('error', () => undefined);
    this.closed = new Promise((resolve) => {
      raw.once('close', () => {
        const id = raw.id;
        const reset = id === undefined ? undefined : tap.remoteReset(id);
        resolve({
          neverWritten: !(id !== undefined && tap.wroteHeaders(id)) || reset === REFUSED_STREAM,
          remoteReset: reset !== undefined,
          resetCode: raw.rstCode,
          grpcStatus,
          grpcMessage,
          httpStatus,
        });
      });
    });
  }

  /** The id of the stream on its connection. */
  get id(): number {
    return this.#raw.id ?? 0;
  }

  /** Writes the bytes; `flushed` is called once the connection has taken them. */
  write(bytes: Uint8Array, flushed?: () => void): void {
    this.#raw.write(
      bytes,
      flushed === undefined
        ? undefined
        : () => {
            flushed();
          },
    );
  }

  /**
   * Writes bytes and settles once the connection took them, which is after the window of the stream let them go: a
   * writer that waits for it is slowed to the pace its peer reads at. It settles where the stream closed under it.
   */
  send(bytes: Uint8Array): Promise<void> {
    return new Promise((resolve) => {
      this.#raw.write(bytes, () => {
        resolve();
      });
    });
  }

  end(): void {
    this.#raw.end();
  }

  /** Ends the request and reads the rest of the response unread, so that the stream closes. */
  discard(): void {
    this.#raw.end();
    this.#raw.resume();
  }

  /**
   * Gives the stream up: the peer is told it is cancelled, and nothing more is read of it. The stream is aborted
   * rather than closed because closing ends the request first, and whether that END_STREAM goes out before the
   * reset depends on whether a write is still pending.
   */
  cancel(): void {
    this.#abandoning.abort();
  }

  /** The body of the response. A response that has a body does not close until its body is read; one with no body closes on its own once its trailers have arrived. */
  async *chunks(): AsyncGenerator<Buffer> {
    for await (const chunk of this.#raw as AsyncIterable<Buffer>) {
      yield chunk;
    }
  }
}

/** The `grpc-message` as text; one that is no percent-encoding is kept as the node sent it. */
export function decodeGrpcMessage(raw: string): string {
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

function dial(target: Target, address: string, givenUp: () => ConnectFailed): Promise<net.Socket> {
  return new Promise((resolve, reject) => {
    const socket =
      target.tls === undefined
        ? net.connect({ host: target.host, port: target.port })
        : tls.connect({
            host: target.host,
            port: target.port,
            ALPNProtocols: ['h2'],
            ...(target.tls.authority === undefined ? {} : { ca: target.tls.authority }),
          });
    socket.setNoDelay(true);
    const abandon = (): void => {
      socket.destroy();
      reject(givenUp());
    };
    target.signal?.addEventListener('abort', abandon, { once: true });
    socket.once(target.tls === undefined ? 'connect' : 'secureConnect', () => {
      target.signal?.removeEventListener('abort', abandon);
      if (socket instanceof tls.TLSSocket && socket.alpnProtocol !== 'h2') {
        socket.destroy();
        reject(new ConnectFailed(`the node at ${address} does not speak h2`));
        return;
      }
      resolve(socket);
    });
    socket.once('error', (cause) => {
      target.signal?.removeEventListener('abort', abandon);
      reject(new ConnectFailed(`the node at ${address} could not be reached`, { cause }));
    });
    if (target.signal?.aborted === true) {
      abandon();
    }
  });
}

/** The socket as HTTP/2 sees it, with the frames of both directions read on their way past. */
function tapped(socket: net.Socket, tap: FrameTap): Duplex {
  const duplex: Duplex = new Duplex({
    read() {
      // the session reads eagerly, and HTTP/2 flow control bounds what the peer may send
    },
    write(chunk: Buffer, _encoding, done) {
      tap.feedOutbound(chunk);
      socket.write(chunk, done);
    },
    final(done) {
      socket.end(done);
    },
    destroy(error, done) {
      socket.destroy();
      done(error);
    },
  });
  socket.on('data', (chunk: Buffer) => {
    try {
      tap.feedInbound(chunk);
    } catch (error) {
      duplex.destroy(error as Error);
      return;
    }
    duplex.push(chunk);
  });
  socket.on('end', () => {
    duplex.push(null);
  });
  socket.on('error', (error) => {
    duplex.destroy(error);
  });
  socket.on('close', () => {
    duplex.destroy();
  });
  return duplex;
}
