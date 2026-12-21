import net from 'node:net';

const FRAME_HEADER_BYTES = 9;
const HEADERS = 1;
const END_STREAM = 1;

/**
 * A relay in front of a scripted peer that, once armed, holds every whole HTTP/2 frame the peer sends and hands the
 * client all of them as one socket write when a HEADERS frame ends a stream: the head, the messages and the trailers of a
 * response then reach the client in one read, which a network may do but a test cannot otherwise make happen.
 */
export class CoalescingRelay {
  readonly port: number;
  readonly #server: net.Server;
  readonly #sockets: Set<net.Socket>;
  readonly #state: { armed: boolean; frames: number[] };

  private constructor(
    server: net.Server,
    port: number,
    sockets: Set<net.Socket>,
    state: { armed: boolean; frames: number[] },
  ) {
    this.#server = server;
    this.port = port;
    this.#sockets = sockets;
    this.#state = state;
  }

  static async start(upstreamPort: number): Promise<CoalescingRelay> {
    const sockets = new Set<net.Socket>();
    const state = { armed: false, frames: [] as number[] };
    const server = net.createServer((client) => {
      const upstream = net.connect(upstreamPort, '127.0.0.1');
      sockets.add(client).add(upstream);
      client.on('error', () => undefined);
      upstream.on('error', () => undefined);
      client.on('close', () => upstream.destroy());
      upstream.on('close', () => client.destroy());
      client.pipe(upstream);
      let unparsed: Buffer = Buffer.alloc(0);
      let held: Buffer[] = [];
      upstream.on('data', (chunk: Buffer) => {
        unparsed = Buffer.concat([unparsed, chunk]);
        while (unparsed.length >= FRAME_HEADER_BYTES) {
          const size = FRAME_HEADER_BYTES + unparsed.readUIntBE(0, 3);
          if (unparsed.length < size) {
            break;
          }
          const frame = unparsed.subarray(0, size);
          unparsed = unparsed.subarray(size);
          if (!state.armed) {
            client.write(frame);
            continue;
          }
          held.push(frame);
          const endsStream =
            frame.readUInt8(3) === HEADERS && (frame.readUInt8(4) & END_STREAM) !== 0;
          if (endsStream) {
            state.armed = false;
            state.frames.push(held.length);
            client.write(Buffer.concat(held));
            held = [];
          }
        }
      });
    });
    await new Promise<void>((resolve) => {
      server.listen(0, '127.0.0.1', resolve);
    });
    return new CoalescingRelay(server, (server.address() as net.AddressInfo).port, sockets, state);
  }

  /** How many frames each write that was held and released carried. */
  get releasedFrames(): readonly number[] {
    return this.#state.frames;
  }

  /** From now, what the peer sends is held until a stream of it ends, and then given to the client as one write. */
  arm(): void {
    this.#state.armed = true;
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
}
