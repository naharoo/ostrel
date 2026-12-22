import { connect } from 'node:net';

/** Puts one request to a published port: `undefined` once the node answered, otherwise what was found instead. */
export type Probe = (host: string, port: number) => Promise<string | undefined>;

/** The time a wait for a condition is bounded by, and the pause between two looks at it. */
export interface PollClock {
  now(): number;
  pause(): Promise<void>;
}

const PAUSE_MS = 25;
const ATTEMPT_MS = 500;
const HTTP = 'HTTP/1.';

export const realClock: PollClock = {
  now: () => performance.now(),
  pause: () =>
    new Promise<void>((resolve) => {
      setTimeout(resolve, PAUSE_MS);
    }),
};

/**
 * The probe that sends an HTTP request and takes a status line, of any status, as the answer. A connection
 * that is merely accepted proves only the host's forwarder, which accepts with nothing listening behind it.
 */
export const httpAnswer: Probe = (host, port) =>
  new Promise<string | undefined>((resolve) => {
    const socket = connect({ host, port });
    let seen = '';
    const settle = (found: string | undefined): void => {
      socket.destroy();
      resolve(found);
    };
    socket.setTimeout(ATTEMPT_MS, () => {
      settle(
        seen === ''
          ? 'no reply within the attempt'
          : `answered with something that is not HTTP: ${seen}`,
      );
    });
    socket.on('connect', () => {
      socket.write(`GET / HTTP/1.1\r\nHost: ${host}:${String(port)}\r\nConnection: close\r\n\r\n`);
    });
    socket.on('data', (chunk: Buffer) => {
      seen += chunk.toString('latin1');
      if (seen.length >= HTTP.length) {
        settle(
          seen.startsWith(HTTP)
            ? undefined
            : `answered with something that is not HTTP: ${seen.slice(0, HTTP.length)}`,
        );
      }
    });
    socket.on('error', (error) => {
      settle(error.message);
    });
    socket.on('close', () => {
      settle(
        seen === ''
          ? 'the connection was closed without a reply'
          : `answered with something that is not HTTP: ${seen}`,
      );
    });
  });

/**
 * Waits until each of `ports` on `host` answers a request, within one bound of `withinMs` for all of them, and
 * says which port gave no reply and what its last attempt found.
 */
export async function untilAnswering(
  host: string,
  ports: readonly number[],
  probe: Probe,
  clock: PollClock,
  withinMs: number,
): Promise<void> {
  const deadline = clock.now() + withinMs;
  for (const port of ports) {
    let found = await probe(host, port);
    while (found !== undefined) {
      if (clock.now() >= deadline) {
        throw new Error(
          `the published port ${host}:${String(port)} gave no reply within ${String(withinMs)} ms; the last attempt found: ${found}`,
        );
      }
      await clock.pause();
      found = await probe(host, port);
    }
  }
}
