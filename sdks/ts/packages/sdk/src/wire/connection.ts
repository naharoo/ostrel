import http2 from 'node:http2';
import net from 'node:net';
import { Duplex } from 'node:stream';

import { deferred } from '../deferred.js';
import { FrameTap } from './frame-tap.js';

const REFUSED_STREAM = http2.constants.NGHTTP2_REFUSED_STREAM;

export interface Target {
  readonly host: string;
  readonly port: number;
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
    const session = http2.connect(`http://${address}`, {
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
      if (target.signal?.aborted === true) {
        fail();
      }
    });
    return new Connection(session, tap);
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
    return new WireStream(
      this.#session.request({
        ':method': 'POST',
        ':path': path,
        'content-type': 'application/grpc',
        te: 'trailers',
        ...headers,
      }),
      this.#tap,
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
  readonly #raw: http2.ClientHttp2Stream;

  constructor(raw: http2.ClientHttp2Stream, tap: FrameTap) {
    this.#raw = raw;
    let grpcStatus: number | undefined;
    const noteStatus = (headers: http2.IncomingHttpHeaders): void => {
      const status = headers['grpc-status'];
      if (typeof status === 'string') {
        grpcStatus = Number(status);
      }
    };
    raw.on('response', noteStatus);
    raw.on('trailers', noteStatus);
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
        });
      });
    });
  }

  write(bytes: Uint8Array): void {
    this.#raw.write(bytes);
  }

  end(): void {
    this.#raw.end();
  }

  /** The body of the response; read it to the end, since the stream does not close before. */
  async *chunks(): AsyncGenerator<Buffer> {
    for await (const chunk of this.#raw as AsyncIterable<Buffer>) {
      yield chunk;
    }
  }
}

function dial(target: Target, address: string, givenUp: () => ConnectFailed): Promise<net.Socket> {
  return new Promise((resolve, reject) => {
    const socket = net.connect({ host: target.host, port: target.port });
    socket.setNoDelay(true);
    const abandon = (): void => {
      socket.destroy();
      reject(givenUp());
    };
    target.signal?.addEventListener('abort', abandon, { once: true });
    socket.once('connect', () => {
      target.signal?.removeEventListener('abort', abandon);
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
      socket.resume();
    },
    write(chunk: Buffer, _encoding, done) {
      try {
        tap.feedOutbound(chunk);
      } catch (error) {
        done(error as Error);
        return;
      }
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
    if (!duplex.push(chunk)) {
      socket.pause();
    }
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
