import { describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { recordingLog } from '../testing/recording-log.js';
import { Stop } from './ctx.js';
import { Port } from './stream.js';
import { IncomingError, SendError } from './stream-errors.js';
import type { StreamKind, StreamStart } from './stream-start.js';

function start(kind: StreamKind, changes: Partial<StreamStart> = {}): StreamStart {
  return {
    kind,
    firstItemCarried: false,
    credits: 0,
    creditBytes: 0,
    maxItemBytes: Number.POSITIVE_INFINITY,
    maxItems: undefined,
    ...changes,
  };
}

function made(
  kind: StreamKind,
  changes: Partial<StreamStart> = {},
  first: Uint8Array | undefined = undefined,
) {
  const stop = new Stop();
  const wakes = { count: 0 };
  const log = recordingLog();
  const port = new Port(
    start(kind, changes),
    first,
    stop,
    () => {
      wakes.count += 1;
    },
    log,
  );
  return { port, stop, wakes, log };
}

const bytes = (...values: number[]): Uint8Array => Uint8Array.from(values);

async function read(port: Port): Promise<(Uint8Array | Error)[]> {
  const read: (Uint8Array | Error)[] = [];
  try {
    for await (const item of port.incoming.items()) {
      read.push(item);
    }
  } catch (error) {
    read.push(error as Error);
  }
  return read;
}

describe('the items of the caller', () => {
  it('are read in the order they were sent, ending when the caller half-closed', async () => {
    const { port } = made('channel');
    port.item(1, bytes(1));
    port.item(2, bytes(2));
    port.halfClose(3);
    expect(await read(port)).toEqual([bytes(1), bytes(2)]);
    expect(await read(port)).toEqual([]);
  });

  it('start with the item the invocation carried, which is item one', async () => {
    const { port } = made('streamRequest', { firstItemCarried: true }, bytes(9));
    port.item(2, bytes(8));
    port.halfClose(3);
    expect(await read(port)).toEqual([bytes(9), bytes(8)]);
  });

  it('are waited for while none came, and a read that waits is woken by the one that arrives', async () => {
    const { port } = made('channel');
    const reading = read(port);
    port.item(1, bytes(1));
    port.halfClose(2);
    expect(await bounded('the items', reading)).toEqual([bytes(1)]);
  });

  it('grant the caller credit for the item taken, once per item and with its bytes', async () => {
    const { port, wakes } = made('channel');
    port.item(1, bytes(1, 2, 3));
    port.item(2, bytes(4));
    port.halfClose(3);
    expect(port.hasOutbound()).toBe(false);
    await read(port);
    expect(wakes.count).toBe(2);
    expect(port.hasOutbound()).toBe(true);
    expect(port.takeOutbound(5)).toEqual([{ kind: 'credits', items: 2, bytes: 4 }]);
    expect(port.hasOutbound()).toBe(false);
    expect(port.takeOutbound(5)).toEqual([]);
  });

  it('end with an error where an item comes out of order, after the items before it were read', async () => {
    const { port } = made('channel');
    port.item(1, bytes(1));
    port.item(3, bytes(3));
    port.item(2, bytes(2));
    const items = await read(port);
    expect(items).toEqual([bytes(1), IncomingError.outOfOrder(2, 3)]);
    expect(items[1]).toBeInstanceOf(IncomingError);
    expect((items[1] as IncomingError).message).toBe(
      "the caller's item 3 came where item 2 was due",
    );
    expect(await read(port)).toEqual([]);
  });

  it('end with an error where an item comes after the half-close', async () => {
    const { port } = made('channel');
    port.halfClose(1);
    port.item(1, bytes(1));
    const [error] = await read(port);
    expect(error).toEqual(IncomingError.itemAfterHalfClose());
  });

  it('end with an error where the half-close is numbered other than the next item, or moves', async () => {
    const wrong = made('channel');
    wrong.port.halfClose(4);
    expect(await read(wrong.port)).toEqual([IncomingError.outOfOrder(1, 4)]);
    const moved = made('channel');
    moved.port.halfClose(1);
    moved.port.halfClose(1);
    moved.port.halfClose(2);
    expect(await read(moved.port)).toEqual([IncomingError.itemAfterHalfClose()]);
  });

  it('are no more after an error, whatever the caller sends', async () => {
    const { port } = made('channel');
    port.item(5, bytes(1));
    port.item(1, bytes(1));
    port.halfClose(1);
    expect(await read(port)).toEqual([IncomingError.outOfOrder(1, 5)]);
    port.item(1, bytes(2));
    port.halfClose(1);
    expect(await read(port)).toEqual([]);
  });

  it('end with the reason the attempt was stopped for, the unread items dropped', async () => {
    const { port, stop } = made('channel');
    port.item(1, bytes(1));
    stop.stop({ kind: 'requested', reason: 'no' });
    expect(await read(port)).toEqual([IncomingError.stopped({ kind: 'requested', reason: 'no' })]);
    expect(await read(port)).toEqual([]);
  });

  it('end with the reason the attempt is stopped for while a read waits', async () => {
    const { port, stop } = made('channel');
    const reading = read(port);
    stop.stop({ kind: 'gone' });
    expect(await bounded('the stop', reading)).toEqual([IncomingError.stopped({ kind: 'gone' })]);
  });

  it('are ignored, with a log, on a call that has no channel up', () => {
    const { port, log } = made('requestStream');
    port.item(1, bytes(1));
    port.halfClose(1);
    expect(log.entries.map((entry) => entry.message)).toEqual([
      'an item came for a call that has no channel up',
      'a half-close came for a call that has no channel up',
    ]);
  });
});

describe('the items of the handler', () => {
  it('are written once the caller granted credit, numbered from one, and the session is woken', async () => {
    const { port, wakes } = made('channel', { credits: 2, creditBytes: 100 });
    await port.sender.send(bytes(1));
    await port.sender.send(bytes(2, 2));
    expect(wakes.count).toBe(2);
    expect(port.hasOutbound()).toBe(true);
    expect(port.takeOutbound(1)).toEqual([{ kind: 'item', seq: 1, payload: bytes(1) }]);
    expect(port.takeOutbound(5)).toEqual([{ kind: 'item', seq: 2, payload: bytes(2, 2) }]);
  });

  it('wait for credit while there is none, and go when the caller grants it', async () => {
    const { port } = made('channel');
    let sent = false;
    const sending = port.sender.send(bytes(1)).then(() => {
      sent = true;
    });
    await Promise.resolve();
    expect(sent).toBe(false);
    port.credits(1, 10);
    await bounded('the item', sending);
    expect(port.takeOutbound(5)).toEqual([{ kind: 'item', seq: 1, payload: bytes(1) }]);
  });

  it('wait for bytes as well as for a count', async () => {
    const { port } = made('channel', { credits: 5, creditBytes: 1 });
    let sent = false;
    const sending = port.sender.send(bytes(1, 2, 3)).then(() => {
      sent = true;
    });
    await Promise.resolve();
    expect(sent).toBe(false);
    port.credits(0, 2);
    await bounded('the item', sending);
  });

  it('are written before the grant for the items the handler read, which fills what room is left', async () => {
    const { port } = made('channel', { credits: 5, creditBytes: 10 });
    port.item(1, bytes(1));
    port.halfClose(2);
    await read(port);
    await port.sender.send(bytes(7));
    await port.sender.send(bytes(8));
    expect(port.takeOutbound(2)).toEqual([
      { kind: 'item', seq: 1, payload: bytes(7) },
      { kind: 'item', seq: 2, payload: bytes(8) },
    ]);
    expect(port.takeOutbound(2)).toEqual([{ kind: 'credits', items: 1, bytes: 1 }]);
  });

  it('are refused once the attempt was stopped, whether or not credit is there', async () => {
    const { port, stop } = made('channel', { credits: 1, creditBytes: 10 });
    stop.stop({ kind: 'deadline_passed' });
    await expect(port.sender.send(bytes(1))).rejects.toEqual(
      SendError.stopped({ kind: 'deadline_passed' }),
    );
  });

  it('are refused where the handler waits for credit and the attempt is stopped', async () => {
    const { port, stop } = made('channel');
    const sending = port.sender.send(bytes(1));
    stop.stop({ kind: 'gone' });
    await expect(bounded('the refusal', sending)).rejects.toEqual(
      SendError.stopped({ kind: 'gone' }),
    );
  });

  it('are refused where one is over the largest the op allows, before it waits for credit', async () => {
    const { port } = made('channel', { maxItemBytes: 2 });
    await expect(port.sender.send(bytes(1, 2, 3))).rejects.toEqual(SendError.itemTooLarge(3, 2));
    expect(SendError.itemTooLarge(3, 2).message).toBe(
      'an item of 3 bytes is over the 2 the op allows',
    );
  });

  it('are refused where the op allows no more, after the ones it allows were sent', async () => {
    const { port } = made('channel', { credits: 9, creditBytes: 99, maxItems: 1 });
    await port.sender.send(bytes(1));
    await expect(port.sender.send(bytes(2))).rejects.toEqual(SendError.tooManyItems(1));
    expect(SendError.tooManyItems(1).message).toBe('the op allows 1 items and all were sent');
  });

  it('get credits ignored, with a log, on a call that has no channel down', () => {
    const { port, log } = made('streamRequest');
    port.credits(1, 1);
    expect(log.entries.map((entry) => entry.message)).toEqual([
      'credits came for a call that has no channel down',
    ]);
  });
});
