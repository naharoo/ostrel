import net from 'node:net';

const CLIENT_PREFACE_BYTES = 24;
const FRAME_HEADER_BYTES = 9;
const DATA = 0;
const HEADERS = 1;
const RST_STREAM = 3;
const END_STREAM = 0x1;

/** What a client sent on one stream, in order: `HEADERS`, `DATA`, either with `+END` where it carried END_STREAM, and `RST:<code>`. */
export type SentFrames = readonly string[];

/** A relay between a client and a peer that reads the frames the client sends, which the peer's own stream API does not tell apart (it reports a reset as an end too). */
export class FrameRecorder {
  readonly port: number;
  readonly #server: net.Server;
  readonly #sockets = new Set<net.Socket>();
  readonly #sent = new Map<number, string[]>();
  #buffer: Buffer = Buffer.alloc(0);
  #prefaced = false;

  private constructor(server: net.Server, port: number) {
    this.#server = server;
    this.port = port;
  }

  static async start(peerPort: number): Promise<FrameRecorder> {
    const reading: { read: (chunk: Buffer) => void; hold: (socket: net.Socket) => void } = {
      read: () => undefined,
      hold: () => undefined,
    };
    const server = net.createServer((client) => {
      const peer = net.connect(peerPort, '127.0.0.1');
      reading.hold(client);
      reading.hold(peer);
      client.on('data', (chunk: Buffer) => {
        reading.read(chunk);
        peer.write(chunk);
      });
      peer.on('data', (chunk: Buffer) => client.write(chunk));
      client.on('error', () => undefined);
      peer.on('error', () => undefined);
      client.on('close', () => peer.destroy());
      peer.on('close', () => client.destroy());
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const address = server.address();
    if (address === null || typeof address === 'string') {
      throw new Error('the recorder listens on no port');
    }
    const recorder = new FrameRecorder(server, address.port);
    reading.read = (chunk) => {
      recorder.#read(chunk);
    };
    reading.hold = (socket) => {
      recorder.#sockets.add(socket);
    };
    return recorder;
  }

  /** The frames the client sent on its first stream. */
  firstStream(): SentFrames {
    const [first] = [...this.#sent.entries()].sort(([a], [b]) => a - b);
    return first === undefined ? [] : first[1];
  }

  async stop(): Promise<void> {
    for (const socket of this.#sockets) {
      socket.destroy();
    }
    await new Promise<void>((resolve) => {
      this.#server.close(() => {
        resolve();
      });
    });
  }

  #read(chunk: Buffer): void {
    this.#buffer = Buffer.concat([this.#buffer, chunk]);
    if (!this.#prefaced) {
      if (this.#buffer.length < CLIENT_PREFACE_BYTES) {
        return;
      }
      this.#buffer = this.#buffer.subarray(CLIENT_PREFACE_BYTES);
      this.#prefaced = true;
    }
    while (this.#buffer.length >= FRAME_HEADER_BYTES) {
      const length = this.#buffer.readUIntBE(0, 3);
      if (this.#buffer.length < FRAME_HEADER_BYTES + length) {
        return;
      }
      const type = this.#buffer.readUInt8(3);
      const flags = this.#buffer.readUInt8(4);
      const stream = this.#buffer.readUInt32BE(5) & 0x7fffffff;
      const payload = this.#buffer.subarray(FRAME_HEADER_BYTES, FRAME_HEADER_BYTES + length);
      this.#buffer = this.#buffer.subarray(FRAME_HEADER_BYTES + length);
      const ended = (flags & END_STREAM) === 0 ? '' : '+END';
      const note =
        type === DATA
          ? `DATA${ended}`
          : type === HEADERS
            ? `HEADERS${ended}`
            : type === RST_STREAM
              ? `RST:${String(payload.readUInt32BE(0))}`
              : undefined;
      if (stream !== 0 && note !== undefined) {
        this.#sent.set(stream, [...(this.#sent.get(stream) ?? []), note]);
      }
    }
  }
}
