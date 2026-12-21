import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { FakeWire, closure } from '../testing/fake-wire.js';
import { cleanAfterEach, rig } from '../testing/gateway-rig.js';
import { type PeerStream } from '../testing/scripted-peer.js';
import { waits } from '../time.js';
import { TokenError } from '../token.js';
import { RpcFailed } from './gateway.js';
import {
  SessionClientFrameSchema,
  SessionServerFrameSchema,
  type SessionClientFrame,
  type SessionServerFrame,
} from './gen/ostrel/gateway/v1/gateway_pb.js';
import { encodeMessage } from './grpc.js';
import {
  OUTGOING_FRAMES,
  SessionEnd,
  SessionStream,
  openSession,
  type SessionBroken,
} from './session-stream.js';

cleanAfterEach();

const CAPABILITIES = 'drain_ack,progress,resume,streams';
const BOUND_MS = 2_000;

const hello: SessionClientFrame = create(SessionClientFrameSchema, {
  frame: { case: 'hello', value: { sdk: 'ostrel-ts', protocol: 'ostrel.gateway.v1' } },
});

const drained = create(SessionServerFrameSchema, { frame: { case: 'drained', value: {} } });
const welcome = create(SessionServerFrameSchema, {
  frame: { case: 'welcome', value: { sessionId: 's_1' } },
});

const bytesOf = (frame: SessionServerFrame): Uint8Array =>
  toBinary(SessionServerFrameSchema, frame);

function settled<T>(promise: Promise<T>): Promise<T | Error> {
  return promise.catch((error: unknown) => error as Error);
}

async function clientFrame(peer: PeerStream): Promise<SessionClientFrame> {
  return fromBinary(SessionClientFrameSchema, await bounded('the frame', peer.nextRequest()));
}

async function opening() {
  const r = await rig();
  const pending = openSession(r.gateway.sessionLink, hello, CAPABILITIES, BOUND_MS);
  const peer = await bounded('the stream', r.peer.nextStream());
  return { ...r, pending, stream: peer };
}

async function opened() {
  const o = await opening();
  await bounded('the hello', o.stream.requestRead);
  o.stream.open();
  const session = await bounded('the session', o.pending);
  return { ...o, session };
}

describe('the opening of a session', () => {
  it('writes the Hello first, with the token, the sdk and the features of a responder', async () => {
    const { stream, pending } = await opening();
    expect(stream.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Session');
    expect(stream.headers.authorization).toBe('Bearer token-1');
    expect(stream.headers['ostrel-sdk']).toBe('ostrel-ts/0.1.0');
    expect(stream.headers['ostrel-capabilities']).toBe(CAPABILITIES);
    expect(await clientFrame(stream)).toEqual(hello);
    stream.open();
    await bounded('the session', pending);
  });

  it('is refused with the status the node answered, which proves nothing of what was written', async () => {
    const { stream, pending } = await opening();
    stream.trailersOnly(7, 'not for you');
    const failure = await bounded('the refusal', settled(pending));
    expect(failure).toBeInstanceOf(RpcFailed);
    expect((failure as RpcFailed).failure).toEqual({
      kind: 'refused',
      code: 'PERMISSION_DENIED',
      status: 'not for you',
      neverWritten: false,
    });
  });

  it('renews the token once where the node refused it, and opens with the new one', async () => {
    const { stream, pending, peer, tokens } = await opening();
    stream.trailersOnly(16, 'expired');
    const second = await bounded('the second stream', peer.nextStream());
    expect(second.headers.authorization).toBe('Bearer token-2');
    expect(tokens.renewals).toBe(1);
    second.open();
    await bounded('the session', pending);
  });

  it('refuses where the renewed token is refused too, and renews no more', async () => {
    const { stream, pending, peer, tokens } = await opening();
    stream.trailersOnly(16, 'expired');
    const second = await bounded('the second stream', peer.nextStream());
    second.trailersOnly(16, 'still expired');
    const failure = await bounded('the refusal', settled(pending));
    expect((failure as RpcFailed).code).toBe('UNAUTHENTICATED');
    expect((failure as RpcFailed).failure).toEqual({
      kind: 'refused',
      code: 'UNAUTHENTICATED',
      neverWritten: false,
      status: 'still expired',
    });
    expect(tokens.renewals).toBe(1);
  });

  it('is given up where no node answers within the bound, and the shared connection with it', async () => {
    const { manual, pending, stream, dialed, gateway } = await opening();
    await bounded('the hello', stream.requestRead);
    await bounded('the bound', manual.untilDue(waits.sessionOpen, [BOUND_MS]));
    manual.advance(BOUND_MS);
    const failure = await bounded('the failure', settled(pending));
    expect((failure as RpcFailed).failure).toEqual({ kind: 'no_node_answered' });
    const again = openSession(gateway.sessionLink, hello, CAPABILITIES, BOUND_MS);
    again.catch(() => undefined);
    await bounded('a new connection', gateway.sessionLink.time.sleep(waits.connect, 0));
    expect(dialed.count).toBe(2);
  });

  it('fails as a missing token where the client has none', async () => {
    const r = await rig();
    r.tokens.failure = TokenError.unreachable('down');
    const failure = await settled(
      openSession(r.gateway.sessionLink, hello, CAPABILITIES, BOUND_MS),
    );
    expect((failure as RpcFailed).failure).toEqual({
      kind: 'no_token',
      cause: TokenError.unreachable('down'),
    });
    expect(r.peer.streamsReceived).toBe(0);
  });

  it('is refused for a token that is no metadata value, before anything is written', async () => {
    const r = await rig();
    r.tokens.held = 'has a space';
    const failure = await settled(
      openSession(r.gateway.sessionLink, hello, CAPABILITIES, BOUND_MS),
    );
    expect(failure).toEqual(
      RpcFailed.refused('INVALID_ARGUMENT', 'the access token is no metadata value', false),
    );
    expect(r.peer.streamsReceived).toBe(0);
  });

  it('fails as an rpc that never reached a node where the connection cannot be made', async () => {
    const r = await rig();
    r.failDials(1);
    const failure = await settled(
      openSession(r.gateway.sessionLink, hello, CAPABILITIES, BOUND_MS),
    );
    expect((failure as RpcFailed).failure).toEqual({
      kind: 'refused',
      code: 'UNAVAILABLE',
      neverWritten: true,
      status: 'the node could not be reached',
    });
  });
});

describe('an open session', () => {
  it('hands out the frames of the node in the order it wrote them', async () => {
    const { session, stream } = await opened();
    stream.write(bytesOf(welcome));
    stream.write(bytesOf(drained));
    expect(await bounded('the first', session.next())).toEqual(welcome);
    expect(await bounded('the second', session.next())).toEqual(drained);
  });

  it('writes the frames of the responder in the order they were sent', async () => {
    const { session, stream } = await opened();
    session.send(hello);
    session.send(create(SessionClientFrameSchema, { frame: { case: 'drain', value: {} } }));
    expect(await clientFrame(stream)).toEqual(hello);
    expect((await clientFrame(stream)).frame.case).toBe('hello');
    expect((await clientFrame(stream)).frame.case).toBe('drain');
  });

  it('ends with the status the node ended it with, after the frames it had written', async () => {
    const { session, stream } = await opened();
    stream.write(bytesOf(welcome));
    stream.finish(14, 'going away');
    expect(await bounded('the frame', session.next())).toEqual(welcome);
    const end = await bounded('the end', settled(session.next()));
    expect(end).toBeInstanceOf(SessionEnd);
    expect((end as SessionEnd).broken).toEqual({
      kind: 'rpc',
      code: 'UNAVAILABLE',
      message: 'going away',
    });
    expect(await bounded('the end again', settled(session.next()))).toBeInstanceOf(SessionEnd);
  });

  it('is a closed stream where the node ended it without a failing status', async () => {
    const { session, stream } = await opened();
    stream.finish(0);
    expect(((await bounded('the end', settled(session.next()))) as SessionEnd).broken).toEqual({
      kind: 'closed',
    });
  });

  it('says why a stream a write found closed ended, as the node told it', async () => {
    const { session, stream } = await opened();
    stream.finish(8, 'busy');
    await bounded('the end', settled(session.next()));
    expect(await bounded('the reason', session.endedBy())).toEqual({
      kind: 'rpc',
      code: 'RESOURCE_EXHAUSTED',
      message: 'busy',
    });
    expect(() => {
      session.send(hello);
    }).toThrow(new SessionEnd({ kind: 'closed' }));
  });

  it('ends the writes of the responder, and gives the stream up when told to', async () => {
    const { session, stream } = await opened();
    session.finish();
    await bounded('the request end', stream.requestEnded);
    session.cancel();
    const end = await bounded('the end', settled(session.next()));
    expect(end).toBeInstanceOf(SessionEnd);
  });
});

describe('the frames of a session that ends in one write', () => {
  const written = (frame: SessionServerFrame): Uint8Array => encodeMessage(bytesOf(frame));

  it('are read before the status of the stream says it failed', () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    wire.deliver(written(welcome));
    wire.close(closure({ grpcStatus: 14, grpcMessage: 'gone' }));
    return bounded('the frame', session.next()).then(async (frame) => {
      expect(frame).toEqual(welcome);
      const end = await bounded('the end', settled(session.next()));
      expect((end as SessionEnd).broken).toEqual({
        kind: 'rpc',
        code: 'UNAVAILABLE',
        message: 'gone',
      });
    });
  });

  it('are read in order, and before the end, by a reader that comes once the stream has ended', async () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    wire.deliver(written(welcome));
    wire.deliver(written(drained));
    wire.close(closure({ grpcStatus: 14, grpcMessage: 'gone' }));
    await bounded('the end of the stream', session.endedBy());
    expect(await bounded('the first frame', session.next())).toEqual(welcome);
    expect(await bounded('the second frame', session.next())).toEqual(drained);
    expect(((await bounded('the end', settled(session.next()))) as SessionEnd).broken).toEqual({
      kind: 'rpc',
      code: 'UNAVAILABLE',
      message: 'gone',
    });
  });

  it('are read in a message that arrives in pieces', async () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    const whole = written(welcome);
    wire.deliver(whole.subarray(0, 3));
    wire.deliver(whole.subarray(3, 7));
    wire.deliver(whole.subarray(7));
    expect(await bounded('the frame', session.next())).toEqual(welcome);
  });

  it('are none where a message was cut short, whatever the status says', async () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    wire.deliver(written(welcome).subarray(0, 6));
    wire.close(closure({ grpcStatus: 14, grpcMessage: 'cut' }));
    expect(((await bounded('the end', settled(session.next()))) as SessionEnd).broken).toEqual({
      kind: 'closed',
    });
  });

  it.each<[string, Uint8Array, SessionBroken]>([
    [
      'compressed',
      Uint8Array.from([1, 0, 0, 0, 0]),
      {
        kind: 'rpc',
        code: 'INTERNAL',
        message: 'a message is compressed, which the sdk neither asks for nor reads',
      },
    ],
    [
      'over the limit',
      Uint8Array.from([0, 0, 0, 4, 0]),
      {
        kind: 'rpc',
        code: 'INTERNAL',
        message: 'a message of 1024 bytes is over the 16 bytes the client takes',
      },
    ],
  ])(
    'end the session with an internal error where a message is %s',
    async (_name, bytes, broken) => {
      const wire = new FakeWire();
      const session = new SessionStream(wire, 16);
      wire.deliver(bytes);
      expect(((await bounded('the end', settled(session.next()))) as SessionEnd).broken).toEqual(
        broken,
      );
    },
  );

  it('end the session with an internal error where a message is no frame', async () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    wire.deliver(encodeMessage(Uint8Array.from([0xff, 0xff, 0xff])));
    const end = (await bounded('the end', settled(session.next()))) as SessionEnd;
    expect(end.broken).toEqual({
      kind: 'rpc',
      code: 'INTERNAL',
      message: expect.any(String) as string,
    });
  });
});

describe('what the connection has not yet taken of what the responder wrote', () => {
  const sent = (count: number, session: SessionStream): void => {
    for (let at = 0; at < count; at += 1) {
      session.send(hello);
    }
  };

  it('leaves the node left for one that stopped reading, once the frames outstanding are too many', () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    sent(OUTGOING_FRAMES, session);
    expect(() => {
      session.send(hello);
    }).toThrow(new SessionEnd({ kind: 'stalled' }));
    wire.flush(1);
    expect(() => {
      session.send(hello);
    }).not.toThrow();
  });

  it('leaves room for the frames of streams only above what is kept for results, heartbeats and grants', () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    const reserved = OUTGOING_FRAMES / 8;
    expect(session.roomForStreams()).toBe(OUTGOING_FRAMES - reserved);
    sent(10, session);
    expect(session.roomForStreams()).toBe(OUTGOING_FRAMES - reserved - 10);
    sent(OUTGOING_FRAMES - reserved - 10, session);
    expect(session.roomForStreams()).toBe(0);
    sent(1, session);
    expect(session.roomForStreams()).toBe(0);
  });

  it('is waited for until the connection has taken a frame, and not at all where there is room', async () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    await bounded('room', session.moreRoom());
    sent(OUTGOING_FRAMES - OUTGOING_FRAMES / 8, session);
    let roomMade = false;
    const waiting = session.moreRoom().then(() => {
      roomMade = true;
    });
    await Promise.resolve();
    expect(roomMade).toBe(false);
    wire.flush(1);
    await bounded('room', waiting);
    expect(roomMade).toBe(true);
  });

  it('is woken for good where the stream closes, since nothing more will be taken', async () => {
    const wire = new FakeWire();
    const session = new SessionStream(wire, 1024);
    sent(OUTGOING_FRAMES - OUTGOING_FRAMES / 8, session);
    const waiting = session.moreRoom();
    wire.close(closure());
    await bounded('the wake', waiting);
  });
});

describe('a session whose head, frames and failing status came in one write', () => {
  async function relayedOpening() {
    const r = await rig({ relayed: true });
    const pending = openSession(r.gateway.sessionLink, hello, CAPABILITIES, BOUND_MS);
    const stream = await bounded('the stream', r.peer.nextStream());
    return { ...r, pending, stream };
  }

  it('is opened with the Welcome the node wrote before the status, which then ends the session', async () => {
    const { stream, pending, relay } = await relayedOpening();
    await bounded('the hello', stream.requestRead);
    relay?.arm();
    stream.open();
    stream.write(bytesOf(welcome));
    stream.finish(14, 'going away');
    const session = await bounded('the session', pending);
    expect(relay?.releasedFrames.at(-1)).toBeGreaterThanOrEqual(3);
    expect(await bounded('the Welcome', session.next())).toEqual(welcome);
    const ended = await bounded('the end', settled(session.next()));
    expect(ended).toBeInstanceOf(SessionEnd);
    expect((ended as SessionEnd).broken).toEqual({
      kind: 'rpc',
      code: 'UNAVAILABLE',
      message: 'going away',
    });
  });

  it('is opened the same way on the new token, after the node refused the first', async () => {
    const { stream, pending, peer, relay } = await relayedOpening();
    stream.trailersOnly(16, 'expired');
    const second = await bounded('the second stream', peer.nextStream());
    await bounded('the hello again', second.requestRead);
    relay?.arm();
    second.open();
    second.write(bytesOf(welcome));
    second.finish(14, 'going away');
    const session = await bounded('the session', pending);
    expect(await bounded('the Welcome', session.next())).toEqual(welcome);
    expect(((await settled(session.next())) as SessionEnd).broken).toEqual({
      kind: 'rpc',
      code: 'UNAVAILABLE',
      message: 'going away',
    });
  });

  it('is read frame by frame, in order, with the status after the last of them, where they all came in one write', async () => {
    const { stream, pending, relay } = await relayedOpening();
    stream.open();
    const session = await bounded('the session', pending);
    relay?.arm();
    stream.write(bytesOf(welcome));
    stream.write(bytesOf(drained));
    stream.write(bytesOf(welcome));
    stream.finish(14, 'going away');
    const read = [
      await bounded('the first frame', session.next()),
      await bounded('the second frame', session.next()),
      await bounded('the third frame', session.next()),
    ];
    expect(read).toEqual([welcome, drained, welcome]);
    expect(((await settled(session.next())) as SessionEnd).broken).toEqual({
      kind: 'rpc',
      code: 'UNAVAILABLE',
      message: 'going away',
    });
  });

  it('is opened, and ended by the status at its first read, where the head and a failing status came in one write with no message', async () => {
    const { stream, pending, relay } = await relayedOpening();
    await bounded('the hello', stream.requestRead);
    relay?.arm();
    stream.open();
    stream.finish(14, 'draining');
    const session = await bounded('the session', pending);
    expect(session).toBeInstanceOf(SessionStream);
    expect(((await settled(session.next())) as SessionEnd).broken).toEqual({
      kind: 'rpc',
      code: 'UNAVAILABLE',
      message: 'draining',
    });
  });

  it('is told apart from a status that came alone, which ends the session with no frame before it', async () => {
    const { stream, pending, relay } = await relayedOpening();
    stream.open();
    const session = await bounded('the session', pending);
    relay?.arm();
    stream.finish(14, 'going away');
    expect(((await settled(session.next())) as SessionEnd).broken).toEqual({
      kind: 'rpc',
      code: 'UNAVAILABLE',
      message: 'going away',
    });
  });
});

describe('the opening of a session on a connection that takes no stream', () => {
  it('is refused as one that never reached a node', async () => {
    const r = await rig({ closed: true });
    const failure = await bounded(
      'the refusal',
      settled(openSession(r.gateway.sessionLink, hello, CAPABILITIES, BOUND_MS)),
    );
    expect(failure).toBeInstanceOf(RpcFailed);
    expect((failure as RpcFailed).failure).toEqual({
      kind: 'refused',
      code: 'UNAVAILABLE',
      status: 'the connection is closed',
      neverWritten: true,
    });
  });
});
