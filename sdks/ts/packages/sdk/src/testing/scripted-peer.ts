import http2 from 'node:http2';
import type { AddressInfo, Socket } from 'node:net';

import { MessageReader, encodeMessage } from '../wire/grpc.js';
import type { Issued } from './certificate.js';

const { constants } = http2;

/** One request stream a scripted peer received. The peer decides what happens to it, and when. */
export class PeerStream {
  /** Resolves once the peer has read a byte of the request body. */
  readonly requestRead: Promise<void>;
  /** Resolves once the peer has read the whole request body. */
  readonly requestEnded: Promise<void>;
  /** Resolves when the stream closes, with the code it was reset with. */
  readonly closed: Promise<{ rstCode: number | undefined }>;
  readonly headers: http2.IncomingHttpHeaders;
  readonly #raw: http2.ServerHttp2Stream;
  readonly #session: http2.Http2Session | undefined;
  readonly #arrived: Uint8Array[] = [];
  readonly #asking: ((message: Uint8Array) => void)[] = [];
  readonly #bodyWaiters: { readonly atLeast: number; readonly resolve: () => void }[] = [];
  #bodyBytes = 0;

  constructor(raw: http2.ServerHttp2Stream, headers: http2.IncomingHttpHeaders = {}) {
    this.#raw = raw;
    this.#session = raw.session;
    this.headers = headers;
    raw.on('error', () => undefined);
    const reader = new MessageReader(Number.MAX_SAFE_INTEGER);
    let firstByte: () => void = () => undefined;
    this.requestRead = new Promise((resolve) => {
      firstByte = resolve;
    });
    this.requestEnded = new Promise((resolve) => {
      raw.once('end', () => {
        resolve();
      });
    });
    this.closed = new Promise((resolve) => {
      raw.once('close', () => {
        resolve({ rstCode: raw.rstCode });
      });
    });
    raw.on('data', (chunk: Buffer) => {
      firstByte();
      this.#bodyBytes += chunk.length;
      for (const waiter of this.#bodyWaiters.splice(0)) {
        if (this.#bodyBytes >= waiter.atLeast) {
          waiter.resolve();
        } else {
          this.#bodyWaiters.push(waiter);
        }
      }
      for (const message of reader.push(chunk)) {
        const asking = this.#asking.shift();
        if (asking === undefined) {
          this.#arrived.push(message);
        } else {
          asking(message);
        }
      }
    });
  }

  /**
   * Settles once the client answered a PING sent now. The client answers after it took every frame the peer sent before,
   * and what the client wrote before it read the ping reaches the peer before the answer, so a message the client had to
   * write by then has arrived: what is absent afterwards was not sent.
   */
  roundTrip(): Promise<void> {
    return new Promise((resolve, reject) => {
      if (this.#session === undefined) {
        reject(new Error('the session of the stream is gone'));
        return;
      }
      this.#session.ping((error) => {
        if (error === null) {
          resolve();
        } else {
          reject(error);
        }
      });
    });
  }

  /** How many messages of the request body arrived that the test has not taken; reading it takes none. */
  unreadMessages(): number {
    return this.#arrived.length;
  }

  /** The next message of the request body that the test has not taken. */
  nextRequest(): Promise<Uint8Array> {
    const message = this.#arrived.shift();
    if (message !== undefined) {
      return Promise.resolve(message);
    }
    return new Promise((resolve) => {
      this.#asking.push(resolve);
    });
  }

  /** Stops reading the request body, so that the window of the stream is not opened again. */
  hold(): void {
    this.#raw.pause();
  }

  /** Reads the request body again. */
  release(): void {
    this.#raw.resume();
  }

  /** Resolves once the peer has read `atLeast` bytes of the request body, framing included. */
  untilBodyBytes(atLeast: number): Promise<void> {
    if (this.#bodyBytes >= atLeast) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      this.#bodyWaiters.push({ atLeast, resolve });
    });
  }

  /** Answers the headers of a response whose messages and status follow; `extra` adds headers to it. */
  open(extra: Readonly<Record<string, string>> = {}): void {
    this.#raw.respond(
      { ':status': 200, 'content-type': 'application/grpc', ...extra },
      { waitForTrailers: true },
    );
  }

  /**
   * Answers the headers, every message and the status in one go, which a node that has the whole answer at hand
   * writes as one batch of frames.
   */
  answerAtOnce(messages: readonly Uint8Array[], grpcStatus: number, grpcMessage?: string): void {
    this.open();
    for (const message of messages) {
      this.write(message);
    }
    this.finish(grpcStatus, grpcMessage);
  }

  write(message: Uint8Array): void {
    this.#raw.write(encodeMessage(message));
  }

  /** Writes bytes as they are, without the framing of a message. */
  writeRaw(bytes: Uint8Array): void {
    this.#raw.write(bytes);
  }

  /** Ends the response of an opened stream with a gRPC status. */
  finish(grpcStatus = 0, grpcMessage?: string): void {
    this.#raw.once('wantTrailers', () => {
      this.#raw.sendTrailers({
        'grpc-status': String(grpcStatus),
        ...(grpcMessage === undefined ? {} : { 'grpc-message': encodeURIComponent(grpcMessage) }),
      });
    });
    this.#raw.end();
  }

  /** Answers a status and nothing else, as a gateway that refuses an rpc does. */
  trailersOnly(grpcStatus: number, grpcMessage?: string): void {
    this.#raw.respond(
      {
        ':status': 200,
        'content-type': 'application/grpc',
        'grpc-status': String(grpcStatus),
        ...(grpcMessage === undefined ? {} : { 'grpc-message': encodeURIComponent(grpcMessage) }),
      },
      { endStream: true },
    );
  }

  get id(): number {
    return this.#raw.id ?? 0;
  }

  reset(code: number): void {
    this.#raw.close(code);
  }

  refuse(): void {
    this.reset(constants.NGHTTP2_REFUSED_STREAM);
  }

  /** Answers with a message and a successful gRPC status. */
  respond(message: Buffer, trailers: Readonly<Record<string, string>> = {}): void {
    this.#raw.respond(
      { ':status': 200, 'content-type': 'application/grpc' },
      { waitForTrailers: true },
    );
    this.#raw.on('wantTrailers', () => {
      this.#raw.sendTrailers({ 'grpc-status': '0', ...trailers });
    });
    this.#raw.end(message);
  }
}

/** An HTTP/2 peer a test scripts: it receives streams and does what the test says to each, once the test has seen it read. */
export class ScriptedPeer {
  readonly port: number;
  readonly #server: http2.Http2Server | http2.Http2SecureServer;
  readonly #sessions: http2.ServerHttp2Session[] = [];
  readonly #links: Socket[] = [];
  readonly #received: PeerStream[] = [];
  readonly #waiting: ((stream: PeerStream) => void)[] = [];
  #taken = 0;

  private constructor(server: http2.Http2Server | http2.Http2SecureServer, port: number) {
    this.#server = server;
    this.port = port;
    server.on('connection', (link: Socket) => {
      link.on('error', () => undefined);
      this.#links.push(link);
    });
    server.on('session', (session) => {
      session.on('error', () => undefined);
      this.#sessions.push(session);
    });
    server.on('stream', (raw, headers) => {
      const stream = new PeerStream(raw, headers);
      this.#received.push(stream);
      this.#waiting.shift()?.(stream);
    });
  }

  static async start(
    options: { readonly maxConcurrentStreams?: number; readonly tls?: Issued } = {},
  ): Promise<ScriptedPeer> {
    const settings = { maxConcurrentStreams: options.maxConcurrentStreams ?? 100 };
    const server =
      options.tls === undefined
        ? http2.createServer({ settings })
        : http2.createSecureServer({
            settings,
            key: options.tls.key,
            cert: options.tls.certificate,
            allowHTTP1: false,
          });
    await new Promise<void>((resolve) => {
      server.listen(0, '127.0.0.1', resolve);
    });
    return new ScriptedPeer(server, (server.address() as AddressInfo).port);
  }

  get sessionsOpened(): number {
    return this.#sessions.length;
  }

  get streamsReceived(): number {
    return this.#received.length;
  }

  /** The next stream the peer has not yet been handed. */
  nextStream(): Promise<PeerStream> {
    const stream = this.#received[this.#taken];
    if (stream !== undefined) {
      this.#taken += 1;
      return Promise.resolve(stream);
    }
    return new Promise((resolve) => {
      this.#waiting.push((arrived) => {
        this.#taken += 1;
        resolve(arrived);
      });
    });
  }

  goAway(lastStreamId: number): void {
    this.#sessions.at(-1)?.goaway(constants.NGHTTP2_NO_ERROR, lastStreamId);
  }

  /** Ends the connection as a session the peer destroys does: its streams are reset. */
  dropConnection(): void {
    this.#sessions.at(-1)?.destroy();
  }

  /**
   * Ends the connection as a node that goes away without a word does: the link is closed, nothing is reset, and
   * the only thing the caller ever learns is that the socket ended. A peer that resets says what happened; one
   * that hangs up says nothing, and the two reach an HTTP/2 client by different paths.
   */
  hangUp(): void {
    this.#links.at(-1)?.end();
  }

  async stop(): Promise<void> {
    for (const session of this.#sessions) {
      session.destroy();
    }
    await new Promise<void>((resolve) => {
      this.#server.close(() => {
        resolve();
      });
    });
  }
}
