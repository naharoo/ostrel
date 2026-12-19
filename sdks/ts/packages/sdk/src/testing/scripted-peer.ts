import http2 from 'node:http2';
import type { AddressInfo } from 'node:net';

import type { Issued } from './certificate.js';

const { constants } = http2;

/** One request stream a scripted peer received. The peer decides what happens to it, and when. */
export class PeerStream {
  /** Resolves once the peer has read a byte of the request body. */
  readonly requestRead: Promise<void>;
  readonly #raw: http2.ServerHttp2Stream;

  constructor(raw: http2.ServerHttp2Stream) {
    this.#raw = raw;
    raw.on('error', () => undefined);
    this.requestRead = new Promise((resolve) => {
      raw.once('data', () => {
        resolve();
      });
    });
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
  readonly #received: PeerStream[] = [];
  readonly #waiting: ((stream: PeerStream) => void)[] = [];
  #taken = 0;

  private constructor(server: http2.Http2Server | http2.Http2SecureServer, port: number) {
    this.#server = server;
    this.port = port;
    server.on('session', (session) => {
      session.on('error', () => undefined);
      this.#sessions.push(session);
    });
    server.on('stream', (raw) => {
      const stream = new PeerStream(raw);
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

  dropConnection(): void {
    this.#sessions.at(-1)?.destroy();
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
