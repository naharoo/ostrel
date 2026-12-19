import { afterEach, describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { accepted, completed, keepalive, progress, serverFrame } from '../testing/frames.js';
import { FrameRecorder } from '../testing/frame-recorder.js';
import { ManualTime } from '../testing/manual-time.js';
import { ScriptedPeer, type PeerStream } from '../testing/scripted-peer.js';
import { ProtocolViolation, StreamBroken } from '../outcome.js';
import { waits } from '../time.js';
import { CallStream, StreamEnded } from './call-stream.js';
import { Connection } from './connection.js';
import { encodeMessage } from './grpc.js';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

const DETACH = Uint8Array.from([42]);
const LIMIT = 1024;

interface Opened {
  readonly stream: CallStream;
  readonly peer: PeerStream;
  readonly manual: ManualTime;
  readonly closed: { count: number };
  /** What the client sent on the stream, read from the frames on the wire. */
  readonly recorder: FrameRecorder;
}

async function open(limit = LIMIT): Promise<Opened> {
  const server = await ScriptedPeer.start();
  cleanups.push(() => server.stop());
  const recorder = await FrameRecorder.start(server.port);
  cleanups.push(() => recorder.stop());
  const connection = await bounded(
    'the connection',
    Connection.open({ host: '127.0.0.1', port: recorder.port }),
  );
  cleanups.push(() => {
    connection.close();
  });
  const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {});
  wire.write(encodeMessage(Uint8Array.from([1])));
  const peer = await bounded('the stream', server.nextStream());
  await bounded('the request', peer.requestRead);
  peer.open();
  const manual = new ManualTime();
  const closed = { count: 0 };
  const stream = new CallStream(wire, {
    time: manual.time(),
    limitBytes: limit,
    detach: DETACH,
    onClosed: () => {
      closed.count += 1;
    },
  });
  return { stream, peer, manual, closed, recorder };
}

async function endOf(read: Promise<unknown>): Promise<StreamEnded> {
  const outcome = await bounded(
    'the stream to end',
    read.then(
      () => undefined,
      (error: unknown) => error,
    ),
  );
  expect(outcome).toBeInstanceOf(StreamEnded);
  return outcome as StreamEnded;
}

describe('the frames of a call stream', () => {
  it('come in the order the gateway wrote them', async () => {
    const { stream, peer } = await open();
    peer.write(accepted());
    peer.write(progress(10, 'a'));
    peer.write(completed(Uint8Array.from([7])));
    expect((await bounded('the first', stream.next())).frame.case).toBe('accepted');
    expect((await bounded('the second', stream.next())).frame.case).toBe('progress');
    expect((await bounded('the third', stream.next())).frame.case).toBe('final');
  });

  it('are read as the gateway writes them, one after the reader waited for it', async () => {
    const { stream, peer } = await open();
    const waiting = stream.next();
    peer.write(accepted());
    expect((await bounded('the frame', waiting)).frame.case).toBe('accepted');
  });

  it('leave out the keepalives, which say only that the gateway is alive', async () => {
    const { stream, peer } = await open();
    peer.write(keepalive());
    peer.write(keepalive());
    peer.write(progress(1, 'x'));
    expect((await bounded('the frame', stream.next())).frame.case).toBe('progress');
  });

  it('are a violation when one carries no frame', async () => {
    const { stream, peer } = await open();
    peer.write(serverFrame({}));
    expect((await endOf(stream.next())).ended).toEqual({
      violation: ProtocolViolation.emptyFrame(),
    });
  });
});

describe('a call stream that ends', () => {
  it('is closed when the gateway ended it without a final frame', async () => {
    const { stream, peer } = await open();
    peer.finish(0);
    expect((await endOf(stream.next())).ended).toEqual({ broken: StreamBroken.closed() });
  });

  it('is the gateway status when it ended with one', async () => {
    const { stream, peer } = await open();
    peer.finish(14, 'draining');
    expect((await endOf(stream.next())).ended).toEqual({
      broken: StreamBroken.rpc('UNAVAILABLE', 'draining'),
    });
  });

  it('is closed when the peer reset it with no status', async () => {
    const { stream, peer } = await open();
    peer.reset(2);
    expect((await endOf(stream.next())).ended).toEqual({ broken: StreamBroken.closed() });
  });

  it('is closed when it ended in the middle of a message', async () => {
    const { stream, peer } = await open();
    peer.writeRaw(encodeMessage(accepted()).subarray(0, 4));
    peer.finish(0);
    expect((await endOf(stream.next())).ended).toEqual({ broken: StreamBroken.closed() });
  });

  it('is INTERNAL when a message is no frame', async () => {
    const { stream, peer } = await open();
    peer.write(Uint8Array.from([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]));
    const { ended } = await endOf(stream.next());
    expect(ended).toMatchObject({ broken: { kind: 'rpc', code: 'INTERNAL' } });
    expect((ended as { broken: StreamBroken }).broken.message).toMatch(
      /^the gateway ended the call's stream INTERNAL: a message is no frame: /,
    );
  });

  it('is INTERNAL when a message is over the limit', async () => {
    const { stream, peer } = await open(8);
    peer.write(accepted());
    expect((await endOf(stream.next())).ended).toMatchObject({
      broken: {
        kind: 'rpc',
        code: 'INTERNAL',
        message: expect.stringContaining('is over the 8 bytes the client takes') as string,
      },
    });
  });

  it('is told again by every read after it ended', async () => {
    const { stream, peer } = await open();
    peer.finish(0);
    const first = await endOf(stream.next());
    expect((await endOf(stream.next())).ended).toBe(first.ended);
  });

  it('tells its connection once it is closed, and only once', async () => {
    const { stream, peer, closed } = await open();
    peer.finish(0);
    await endOf(stream.next());
    await endOf(stream.next());
    expect(closed.count).toBe(1);
  });
});

describe('the silence of a call stream', () => {
  it('breaks it after three keepalive intervals without a frame', async () => {
    const { stream, manual } = await open();
    stream.keepaliveEveryMs(1_000);
    const waiting = endOf(stream.next());
    await bounded('the silence to be asleep', manual.untilDue(waits.keepaliveSilence, [3_000]));
    manual.advance(2_999);
    expect(manual.asleep(waits.keepaliveSilence)).toBe(1);
    manual.advance(1);
    expect((await waiting).ended).toEqual({ broken: StreamBroken.silent(3_000) });
  });

  it('is counted again from every keepalive', async () => {
    const { stream, peer, manual } = await open();
    stream.keepaliveEveryMs(1_000);
    const waiting = stream.next();
    await bounded('the first silence', manual.untilDue(waits.keepaliveSilence, [3_000]));
    manual.advance(2_000);
    peer.write(keepalive());
    await bounded('the second silence', manual.untilDue(waits.keepaliveSilence, [5_000]));
    manual.advance(2_999);
    expect(manual.asleep(waits.keepaliveSilence)).toBe(1);
    peer.write(progress(5, 'late'));
    expect((await bounded('the frame', waiting)).frame.case).toBe('progress');
  });

  it('puts its timer out once a frame came', async () => {
    const { stream, peer, manual } = await open();
    peer.write(accepted());
    await bounded('the frame', stream.next());
    expect(manual.asleep(waits.keepaliveSilence)).toBe(0);
  });

  it('is thirty seconds of keepalive interval until the gateway says another', async () => {
    const { stream, manual } = await open();
    const waiting = endOf(stream.next());
    await bounded('the silence', manual.untilDue(waits.keepaliveSilence, [90_000]));
    manual.advance(90_000);
    await waiting;
  });
});

describe('a call stream the caller gives up', () => {
  it('is reset CANCEL with no END_STREAM before it where the gateway was silent for three intervals', async () => {
    const { stream, peer, manual, recorder } = await open();
    stream.keepaliveEveryMs(1_000);
    const waiting = endOf(stream.next());
    await bounded('the silence to be asleep', manual.untilDue(waits.keepaliveSilence, [3_000]));
    manual.advance(3_000);
    await waiting;
    expect(await bounded('the peer to see it close', peer.closed)).toEqual({ rstCode: 8 });
    expect(recorder.firstStream()).toEqual(['HEADERS', 'DATA', 'RST:8']);
  });

  it('is reset CANCEL with no END_STREAM before it where the grace of a detach passed', async () => {
    const { stream, peer, manual, recorder } = await open();
    const detaching = stream.detach();
    await bounded(
      'the detach frame',
      peer.nextRequest().then(() => peer.nextRequest()),
    );
    await bounded('the grace to be asleep', manual.untilDue(waits.detachGrace, [5_000]));
    manual.advance(5_000);
    await bounded('the detach', detaching);
    expect(await bounded('the peer to see it close', peer.closed)).toEqual({ rstCode: 8 });
    expect(recorder.firstStream()).toEqual(['HEADERS', 'DATA', 'DATA', 'RST:8']);
  });
});

describe('a call stream that is detached from', () => {
  it('tells the gateway, and is done once the gateway closed the stream', async () => {
    const { stream, peer } = await open();
    const detaching = stream.detach();
    expect(
      await bounded(
        'the detach frame',
        peer.nextRequest().then(() => peer.nextRequest()),
      ),
    ).toEqual(Buffer.from(DETACH));
    peer.finish(0);
    await bounded('the detach', detaching);
  });

  it('gives the stream up once the grace passed with the gateway still holding it', async () => {
    const { stream, peer, manual } = await open();
    const detaching = stream.detach();
    await bounded(
      'the detach frame',
      peer.nextRequest().then(() => peer.nextRequest()),
    );
    await bounded('the grace to be asleep', manual.untilDue(waits.detachGrace, [5_000]));
    manual.advance(4_999);
    expect(manual.asleep(waits.detachGrace)).toBe(1);
    manual.advance(1);
    await bounded('the detach', detaching);
  });

  it('is done at once when the stream had closed already', async () => {
    const { stream, peer } = await open();
    peer.finish(0);
    await endOf(stream.next());
    await bounded('the detach', stream.detach());
  });
});
