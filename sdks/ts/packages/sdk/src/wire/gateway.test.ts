import { create } from '@bufbuild/protobuf';
import { DurationSchema, timestampFromMs } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';

import { deferred } from '../deferred.js';
import { Interruption, ProtocolViolation, StreamBroken } from '../outcome.js';
import { bounded } from '../testing/bounded.js';
import { CALL_ID, accepted, decodeOf, encodeOf } from '../testing/frames.js';
import { cleanAfterEach, rig } from '../testing/gateway-rig.js';
import { type PeerStream } from '../testing/scripted-peer.js';
import { waits } from '../time.js';
import { TokenError } from '../token.js';
import { ConnectFailed } from './connection.js';
import {
  AttachClientFrameSchema,
  AttachHeaderSchema,
  CallHeaderSchema,
  CallState,
  CallStatusSchema,
  CancelResponseSchema,
  CancelRequestSchema,
  GetCallRequestSchema,
  InvokeClientFrameSchema,
  type CallHeader,
} from './gen/ostrel/gateway/v1/gateway_pb.js';
import { RpcFailed, withTimeLeft, withTimeout } from './gateway.js';

cleanAfterEach();

const header = (timeoutMs?: number): CallHeader =>
  create(CallHeaderSchema, {
    op: 'acme.orders.v1.Orders/Create',
    payload: Uint8Array.from([1]),
    ...(timeoutMs === undefined
      ? {}
      : {
          timeout: {
            seconds: BigInt(Math.floor(timeoutMs / 1000)),
            nanos: (timeoutMs % 1000) * 1_000_000,
          },
        }),
  });

/** The header as the peer reads it off the wire, where bytes are the buffers of what was read. */
const received = (timeoutMs?: number): CallHeader => {
  return create(CallHeaderSchema, { ...header(timeoutMs), payload: Buffer.from([1]) });
};

async function request(peer: PeerStream): Promise<Uint8Array> {
  return bounded('the request', peer.nextRequest());
}

function settled<T>(promise: Promise<T>): Promise<T | Error> {
  return promise.catch((error: unknown) => error as Error);
}

describe('the opening of a call stream', () => {
  it('writes the header of the call with the token, the sdk and the features the caller reads', async () => {
    const { gateway, peer } = await rig();
    const opening = gateway.invoke(header(), 'result');
    const arrived = await bounded('the stream', peer.nextStream());
    expect(arrived.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Invoke');
    expect(arrived.headers.authorization).toBe('Bearer token-1');
    expect(arrived.headers['ostrel-sdk']).toBe('ostrel-ts/0.1.0');
    expect(arrived.headers['ostrel-capabilities']).toBe('attach,cancel_by_key,moved,progress');
    const frame = decodeOf(InvokeClientFrameSchema, await request(arrived));
    expect(frame.frame).toEqual({ case: 'header', value: received() });
    arrived.open();
    await bounded('the stream', opening);
  });

  it('lists the branches among the features where the caller follows a broadcast', async () => {
    const { gateway, peer } = await rig();
    const opening = gateway.invoke(header(), 'branches');
    const arrived = await bounded('the stream', peer.nextStream());
    expect(arrived.headers['ostrel-capabilities']).toBe(
      'attach,broadcast,cancel_by_key,moved,progress',
    );
    arrived.open();
    await bounded('the stream', opening);
  });

  it('answers the stream once the gateway answered, and not before', async () => {
    const { gateway, peer } = await rig();
    let answered = false;
    const opening = gateway.invoke(header(), 'result').then((opened) => {
      answered = true;
      return opened;
    });
    const arrived = await bounded('the stream', peer.nextStream());
    await bounded('the request', arrived.requestRead);
    expect(answered).toBe(false);
    arrived.open();
    arrived.write(accepted());
    const opened = await bounded('the stream', opening);
    expect((await bounded('the frame', opened.stream.next())).frame.case).toBe('accepted');
  });

  it('is refused with no stream when the client has no token', async () => {
    const { gateway, peer, tokens } = await rig();
    tokens.failure = TokenError.unreachable('down');
    const failure = await bounded('the failure', settled(gateway.invoke(header(), 'result')));
    expect(failure).toEqual(RpcFailed.noToken(TokenError.unreachable('down')));
    expect(peer.streamsReceived).toBe(0);
  });
});

describe('a gateway that refuses the opening', () => {
  it('is told with the status it wrote, and the call is sent once', async () => {
    const { gateway, peer } = await rig();
    const opening = settled(gateway.invoke(header(), 'result'));
    const arrived = await bounded('the stream', peer.nextStream());
    arrived.trailersOnly(14, 'draining');
    expect(await bounded('the failure', opening)).toEqual(
      RpcFailed.refused('UNAVAILABLE', 'draining', false),
    );
    expect(peer.streamsReceived).toBe(1);
  });

  it('is asked again with a renewed token when it did not know the token, once', async () => {
    const { gateway, peer, tokens } = await rig();
    const opening = settled(gateway.invoke(header(), 'result'));
    const first = await bounded('the first stream', peer.nextStream());
    first.trailersOnly(16, 'expired');
    const second = await bounded('the second stream', peer.nextStream());
    expect(second.headers.authorization).toBe('Bearer token-2');
    second.trailersOnly(16, 'still not');
    expect(await bounded('the failure', opening)).toEqual(
      RpcFailed.refused('UNAUTHENTICATED', 'still not', false),
    );
    expect(tokens.renewals).toBe(1);
    expect(peer.streamsReceived).toBe(2);
  });

  it('is asked again on a connection of its own when the request provably never reached it', async () => {
    const { gateway, peer } = await rig();
    const opening = gateway.invoke(header(), 'result');
    const first = await bounded('the first stream', peer.nextStream());
    first.refuse();
    const second = await bounded('the second stream', peer.nextStream());
    expect(peer.sessionsOpened).toBe(2);
    second.open();
    await bounded('the stream', opening);
  });

  it('is asked again with the timeout the call has left', async () => {
    const { gateway, peer, manual } = await rig();
    const opening = gateway.invoke(header(10_000), 'result');
    const first = await bounded('the first stream', peer.nextStream());
    await bounded('the bound to be asleep', manual.untilDue(waits.rpcAttempt, [10_000]));
    manual.advance(3_000);
    first.refuse();
    const second = await bounded('the second stream', peer.nextStream());
    const frame = decodeOf(InvokeClientFrameSchema, await request(second));
    expect(frame.frame).toEqual({ case: 'header', value: received(7_000) });
    second.open();
    await bounded('the stream', opening);
  });

  it('is asked a second time once at most, and fails as never written where both sendings were', async () => {
    const { gateway, peer } = await rig();
    const opening = settled(gateway.invoke(header(), 'result'));
    (await bounded('the first stream', peer.nextStream())).refuse();
    (await bounded('the second stream', peer.nextStream())).refuse();
    const failure = await bounded('the failure', opening);
    expect(failure).toBeInstanceOf(RpcFailed);
    expect((failure as RpcFailed).failure.kind).toBe('unwritten');
    expect(peer.streamsReceived).toBe(2);
  });

  it('is asked a second time once at most, and fails with what the node wrote where the second sending was written', async () => {
    const { gateway, peer } = await rig();
    const opening = settled(gateway.invoke(header(), 'result'));
    (await bounded('the first stream', peer.nextStream())).refuse();
    (await bounded('the second stream', peer.nextStream())).trailersOnly(14, 'draining');
    expect(await bounded('the failure', opening)).toEqual(
      RpcFailed.refused('UNAVAILABLE', 'draining', false),
    );
  });

  it('is asked a second time when no connection could be made, and fails as never written', async () => {
    const { gateway, peer, dialed } = await rig();
    await peer.stop();
    const failure = await bounded('the failure', settled(gateway.invoke(header(), 'result')));
    expect(failure).toBeInstanceOf(RpcFailed);
    expect((failure as RpcFailed).failure.kind).toBe('unwritten');
    expect(dialed.count).toBe(2);
  });

  it('fails as never written when the time the call has left is gone, whatever the first sending was', async () => {
    const gate = deferred();
    const { gateway, peer, manual } = await rig({ gate: gate.promise });
    const opening = settled(gateway.invoke(header(3_000), 'result'));
    await bounded('the dial', manual.untilDue(waits.connect, [10_000]));
    manual.advance(3_000);
    gate.resolve();
    (await bounded('the first stream', peer.nextStream())).refuse();
    const failure = await bounded('the failure', opening);
    expect((failure as RpcFailed).failure.kind).toBe('unwritten');
    expect(peer.streamsReceived).toBe(1);
  });
});

describe('what no node can be sent', () => {
  it('is a connection that is closed, which proves nothing was written', async () => {
    const { gateway, dialed } = await rig({ closed: true });
    const failure = await bounded('the failure', settled(gateway.invoke(header(), 'result')));
    expect((failure as RpcFailed).failure.kind).toBe('unwritten');
    expect(dialed.count).toBe(2);
  });

  it('is a call whose token cannot be a header, which the gateway is not asked', async () => {
    const { gateway, peer, tokens } = await rig();
    tokens.held = 'a\nb';
    const failure = await bounded('the failure', settled(gateway.invoke(header(), 'result')));
    expect(failure).toEqual(
      RpcFailed.refused('INVALID_ARGUMENT', 'the access token is no metadata value', false),
    );
    expect(peer.streamsReceived).toBe(0);
  });
});

describe('a connection given up', () => {
  it('is dialled again by the next rpc', async () => {
    const { gateway, peer, dialed } = await rig();
    const opening = gateway.invoke(header(), 'result');
    (await bounded('the stream', peer.nextStream())).open();
    const { generation } = await bounded('the stream', opening);
    gateway.abandonConnection(generation);
    const next = gateway.invoke(header(), 'result');
    (await bounded('the next stream', peer.nextStream())).open();
    await bounded('the next stream', next);
    expect(dialed.count).toBe(2);
  });
});

describe('a sending answered UNAUTHENTICATED', () => {
  it('is a sending that may have been written, so sendings never written after it do not make the call unwritten', async () => {
    const { gateway, peer } = await rig();
    const opening = settled(gateway.invoke(header(), 'result'));
    (await bounded('the first', peer.nextStream())).trailersOnly(16, 'expired');
    (await bounded('the renewed', peer.nextStream())).refuse();
    (await bounded('the resent', peer.nextStream())).refuse();
    const failure = (await bounded('the failure', opening)) as RpcFailed;
    expect(failure.failure.kind).toBe('refused');
  });
});

describe('a connection that could not be made', () => {
  it('is sent past on a connection of its own, which is the second dial', async () => {
    const world = await rig();
    world.failDials(1);
    const opening = world.gateway.invoke(header(), 'result');
    (await bounded('the stream', world.peer.nextStream())).open();
    await bounded('the stream', opening);
    expect(world.dialed.count).toBe(2);
    expect(world.peer.sessionsOpened).toBe(1);
  });
});

describe('a node that accepted the connection and does not answer', () => {
  it('is given up on after the bound of an attempt, with its connection', async () => {
    const { gateway, peer, manual, dialed } = await rig();
    const opening = settled(gateway.invoke(header(), 'result'));
    const arrived = await bounded('the stream', peer.nextStream());
    await bounded('the request', arrived.requestRead);
    await bounded('the bound to be asleep', manual.untilDue(waits.rpcAttempt, [10_000]));
    manual.advance(9_999);
    expect(manual.asleep(waits.rpcAttempt)).toBe(1);
    manual.advance(1);
    expect(await bounded('the failure', opening)).toEqual(RpcFailed.noNodeAnswered());
    const next = gateway.invoke(header(), 'result');
    (await bounded('the next stream', peer.nextStream())).open();
    await bounded('the next stream', next);
    expect(dialed.count).toBe(2);
  });

  it('is given up on no later than the timeout of the call', async () => {
    const { gateway, peer, manual } = await rig();
    const opening = settled(gateway.invoke(header(4_000), 'result'));
    await bounded('the stream', peer.nextStream());
    await bounded('the bound to be asleep', manual.untilDue(waits.rpcAttempt, [4_000]));
    manual.advance(4_000);
    expect(await bounded('the failure', opening)).toEqual(RpcFailed.noNodeAnswered());
  });

  it('is not waited for while the connection is still being made', async () => {
    const gate = deferred();
    const { gateway, peer, manual } = await rig({ gate: gate.promise });
    const opening = gateway.invoke(header(), 'result');
    await bounded('the dial', manual.untilDue(waits.connect, [10_000]));
    expect(manual.asleep(waits.rpcAttempt)).toBe(0);
    gate.resolve();
    const arrived = await bounded('the stream', peer.nextStream());
    await bounded('the bound to be asleep', manual.untilDue(waits.rpcAttempt, [10_000]));
    arrived.open();
    await bounded('the stream', opening);
    expect(manual.asleep(waits.rpcAttempt)).toBe(0);
  });
});

describe('the attachment to a call', () => {
  const attachHeader = create(AttachHeaderSchema, { callId: CALL_ID });

  it('writes the header of the attach with the features of the caller', async () => {
    const { gateway, peer } = await rig();
    const attaching = gateway.attach(attachHeader, 'result');
    const arrived = await bounded('the stream', peer.nextStream());
    expect(arrived.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Attach');
    const frame = decodeOf(AttachClientFrameSchema, await request(arrived));
    expect(frame.frame).toEqual({ case: 'header', value: attachHeader });
    arrived.open();
    await bounded('the stream', attaching);
  });

  it('renews the token once where the gateway did not know it', async () => {
    const { gateway, peer, tokens } = await rig();
    const attaching = gateway.attach(attachHeader, 'result');
    (await bounded('the first', peer.nextStream())).trailersOnly(16);
    const second = await bounded('the second', peer.nextStream());
    expect(second.headers.authorization).toBe('Bearer token-2');
    second.open();
    await bounded('the stream', attaching);
    expect(tokens.renewals).toBe(1);
  });

  it('waits for the gateway as long as the caller gives it where it names no bound', async () => {
    const { gateway, peer, manual } = await rig();
    const attaching = settled(gateway.attach(attachHeader, 'result'));
    const arrived = await bounded('the stream', peer.nextStream());
    expect(manual.started(waits.rpcAttempt)).toBe(0);
    manual.advance(3_600_000);
    expect(manual.asleep(waits.rpcAttempt)).toBe(0);
    arrived.open();
    await bounded('the stream', attaching);
  });

  it('is given up on after the bound it names', async () => {
    const { gateway, peer, manual } = await rig();
    const attaching = settled(gateway.attach(attachHeader, 'result', 2_000));
    await bounded('the stream', peer.nextStream());
    await bounded('the bound to be asleep', manual.untilDue(waits.rpcAttempt, [2_000]));
    manual.advance(2_000);
    expect(await bounded('the failure', attaching)).toEqual(RpcFailed.noNodeAnswered());
  });
});

describe('an attach that names its own wait', () => {
  it('is given up on after the bound it names, on the wait it names', async () => {
    const { gateway, peer, manual } = await rig();
    const attaching = settled(
      gateway.attach(
        create(AttachHeaderSchema, { callId: CALL_ID }),
        'result',
        2_000,
        waits.reattachAttempt,
      ),
    );
    await bounded('the stream', peer.nextStream());
    await bounded('the bound to be asleep', manual.untilDue(waits.reattachAttempt, [2_000]));
    expect(manual.asleep(waits.rpcAttempt)).toBe(0);
    manual.advance(2_000);
    expect(await bounded('the failure', attaching)).toEqual(RpcFailed.noNodeAnswered());
  });
});

describe('what a gateway tells the layers above it', () => {
  it('is the time, the bounds and the backoff it was given, and the wall clock', async () => {
    const { gateway, manual } = await rig();
    manual.setWall(5_000);
    expect(gateway.wallMs()).toBe(5_000);
    expect(gateway.time.now()).toBe(manual.now());
    expect(gateway.bounds.attemptMs).toBe(10_000);
    expect(gateway.backoff.after(3)).toBe(400);
  });
});

describe('a cancel and a status read', () => {
  const statusFields = {
    callId: CALL_ID,
    op: 'acme.orders.v1.Orders/Create',
    state: CallState.RUNNING,
    cancelRequested: true,
    deadline: timestampFromMs(4_000_000_000_000),
  };
  const status = encodeOf(CallStatusSchema, statusFields);

  function answer(arrived: PeerStream, message: Uint8Array = status): void {
    arrived.open();
    arrived.write(message);
    arrived.finish(0);
  }

  it('write the request and read the status the gateway answers', async () => {
    const { gateway, peer } = await rig();
    const cancelling = gateway.cancel(
      create(CancelRequestSchema, {
        selector: { case: 'callId', value: CALL_ID },
        reason: 'because',
      }),
    );
    const arrived = await bounded('the stream', peer.nextStream());
    expect(arrived.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Cancel');
    expect(arrived.headers['ostrel-capabilities']).toBe('attach,cancel_by_key,moved,progress');
    expect(decodeOf(CancelRequestSchema, await request(arrived))).toEqual(
      create(CancelRequestSchema, {
        selector: { case: 'callId', value: CALL_ID },
        reason: 'because',
      }),
    );
    answer(arrived, encodeOf(CancelResponseSchema, { status: statusFields }));
    expect(await bounded('the snapshot', cancelling)).toEqual({
      callId: CALL_ID,
      op: 'acme.orders.v1.Orders/Create',
      state: 'RUNNING',
      cancelRequested: true,
      deadlineMs: 4_000_000_000_000,
      completion: undefined,
    });
  });

  it('read the status of a call for the call that is named', async () => {
    const { gateway, peer } = await rig();
    const reading = gateway.callStatus(
      create(GetCallRequestSchema, { callId: CALL_ID, includeResult: true }),
    );
    const arrived = await bounded('the stream', peer.nextStream());
    expect(arrived.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/GetCall');
    expect(decodeOf(GetCallRequestSchema, await request(arrived))).toEqual(
      create(GetCallRequestSchema, { callId: CALL_ID, includeResult: true }),
    );
    answer(arrived);
    expect(await bounded('the snapshot', reading)).toEqual({
      callId: CALL_ID,
      op: 'acme.orders.v1.Orders/Create',
      state: 'RUNNING',
      cancelRequested: true,
      deadlineMs: 4_000_000_000_000,
      completion: undefined,
    });
  });

  it('are refused with the status the gateway wrote', async () => {
    const { gateway, peer } = await rig();
    const cancelling = settled(gateway.cancel(create(CancelRequestSchema, {})));
    const arrived = await bounded('the stream', peer.nextStream());
    arrived.trailersOnly(5, 'no such call');
    expect(await bounded('the failure', cancelling)).toEqual(
      RpcFailed.refused('NOT_FOUND', 'no such call', false),
    );
  });

  it('are refused as a violation where the status the gateway answers is none', async () => {
    const { gateway, peer } = await rig();
    const cancelling = settled(gateway.cancel(create(CancelRequestSchema, {})));
    answer(
      await bounded('the stream', peer.nextStream()),
      encodeOf(CancelResponseSchema, {
        status: { callId: 'nope', op: 'acme.orders.v1.Orders/Create', state: CallState.RUNNING },
      }),
    );
    expect(await bounded('the failure', cancelling)).toEqual(
      RpcFailed.violated(ProtocolViolation.statusCallNotACallId('nope')),
    );
  });

  it('are refused where the status the gateway answers is no message', async () => {
    const { gateway, peer } = await rig();
    const cancelling = settled(gateway.cancel(create(CancelRequestSchema, {})));
    answer(await bounded('the stream', peer.nextStream()), Uint8Array.from([0xff, 0xff, 0xff]));
    expect(((await bounded('the failure', cancelling)) as RpcFailed).failure).toEqual({
      kind: 'refused',
      code: 'INTERNAL',
      neverWritten: false,
      status: expect.stringMatching(/^the call status is no message: /) as string,
    });
  });

  it('are refused where the answer of a cancel carries no call status', async () => {
    const { gateway, peer } = await rig();
    const cancelling = settled(gateway.cancel(create(CancelRequestSchema, {})));
    answer(await bounded('the stream', peer.nextStream()), encodeOf(CancelResponseSchema, {}));
    expect(await bounded('the failure', cancelling)).toEqual(
      RpcFailed.refused('INTERNAL', 'a cancel answered no call status', false),
    );
  });

  it('are refused where the gateway answers no status at all', async () => {
    const { gateway, peer } = await rig();
    const cancelling = settled(gateway.cancel(create(CancelRequestSchema, {})));
    const arrived = await bounded('the stream', peer.nextStream());
    arrived.open();
    arrived.finish(0);
    expect(await bounded('the failure', cancelling)).toEqual(
      RpcFailed.refused('INTERNAL', 'the gateway answered no call status', false),
    );
  });

  it('are asked again on a connection of their own when no node answers, three askings in all', async () => {
    const { gateway, peer, manual } = await rig();
    const cancelling = settled(gateway.cancel(create(CancelRequestSchema, {})));
    for (const asking of [1, 2, 3]) {
      await bounded(`the asking ${String(asking)}`, peer.nextStream());
      await bounded('the bound to be asleep', manual.untilAsleep(waits.rpcAttempt, 1));
      manual.advance(10_000);
    }
    expect(await bounded('the failure', cancelling)).toEqual(RpcFailed.noNodeAnswered());
    expect(peer.streamsReceived).toBe(3);
    expect(peer.sessionsOpened).toBe(3);
  });

  it('are answered by the asking that a node answers', async () => {
    const { gateway, peer, manual } = await rig();
    const reading = gateway.callStatus(create(GetCallRequestSchema, { callId: CALL_ID }));
    await bounded('the first asking', peer.nextStream());
    await bounded('the bound to be asleep', manual.untilAsleep(waits.rpcAttempt, 1));
    manual.advance(10_000);
    answer(await bounded('the second asking', peer.nextStream()));
    expect(await bounded('the snapshot', reading)).toEqual({
      callId: CALL_ID,
      op: 'acme.orders.v1.Orders/Create',
      state: 'RUNNING',
      cancelRequested: true,
      deadlineMs: 4_000_000_000_000,
      completion: undefined,
    });
  });

  it('renew the token once where the gateway did not know it', async () => {
    const { gateway, peer, tokens } = await rig();
    const reading = gateway.callStatus(create(GetCallRequestSchema, { callId: CALL_ID }));
    (await bounded('the first', peer.nextStream())).trailersOnly(16);
    const second = await bounded('the second', peer.nextStream());
    expect(second.headers.authorization).toBe('Bearer token-2');
    answer(second);
    await bounded('the snapshot', reading);
    expect(tokens.renewals).toBe(1);
  });
});

describe('the token of a gateway', () => {
  it('is held before the rpc that is bounded, so a slow token endpoint is none the node answers for', async () => {
    const { gateway, tokens } = await rig();
    await gateway.holdToken();
    tokens.failure = TokenError.unreachable('down');
    expect(await settled(gateway.holdToken())).toEqual(
      RpcFailed.noToken(TokenError.unreachable('down')),
    );
  });
});

describe('the failure of an rpc', () => {
  const broken = StreamBroken.rpc('UNAVAILABLE', 'draining');

  it('stands in for the stream that broke before the call was accepted', () => {
    expect(RpcFailed.refused('UNAVAILABLE', 'draining', false).beforeAccepted()).toEqual(
      Interruption.beforeAccepted(broken),
    );
    expect(RpcFailed.noNodeAnswered().beforeAccepted()).toEqual(
      Interruption.beforeAccepted(StreamBroken.noNodeAnswered()),
    );
    expect(RpcFailed.violated(ProtocolViolation.emptyFrame()).beforeAccepted()).toEqual(
      Interruption.protocol(ProtocolViolation.emptyFrame()),
    );
  });

  it('stands in for the caller that has no token as a rejection before the call, and as an unknown after it', () => {
    const cause = TokenError.unreachable('down');
    expect(RpcFailed.noToken(cause).beforeAccepted()).toEqual(Interruption.unauthenticated(cause));
    expect(RpcFailed.noToken(cause).onAttach()).toEqual(Interruption.attachUnauthenticated(cause));
    expect(RpcFailed.refused('UNAVAILABLE', 'draining', false).onAttach()).toEqual(
      Interruption.beforeAccepted(broken),
    );
  });

  it('says what it is', () => {
    expect(RpcFailed.refused('UNAVAILABLE', 'draining', false).message).toBe(
      'the gateway answered UNAVAILABLE: draining',
    );
    expect(RpcFailed.noNodeAnswered().message).toBe(
      'no node answered within the bound of an attempt',
    );
    expect(RpcFailed.noToken(TokenError.unreachable('down')).message).toBe(
      'the caller has no access token: the token endpoint cannot be reached: down',
    );
    expect(RpcFailed.violated(ProtocolViolation.emptyFrame()).message).toBe(
      "the gateway broke the call protocol: a server frame of the call's stream carries no frame",
    );
  });

  it('stands in for a call no sending of which reached a node, both before it was accepted and on attach', () => {
    const never = RpcFailed.unwritten('the node at x:1 could not be reached');
    expect(never.message).toBe(
      'no sending of the request reached a node: the node at x:1 could not be reached',
    );
    expect(never.beforeAccepted()).toEqual(
      Interruption.beforeAccepted(
        StreamBroken.neverWritten('the node at x:1 could not be reached'),
      ),
    );
    expect(never.onAttach()).toEqual(never.beforeAccepted());
  });

  it('is a connection that could not be made when it says so, which proves nothing was written', () => {
    expect(
      RpcFailed.fromConnect(new ConnectFailed('the node at x:1 could not be reached')),
    ).toEqual(RpcFailed.refused('UNAVAILABLE', 'the node at x:1 could not be reached', true));
  });
});

describe('the header with the time a call has left', () => {
  it('is the header with that timeout, whatever it had', () => {
    expect(withTimeout(header(10_000), 2_500.5).timeout).toEqual(
      create(DurationSchema, { seconds: 2n, nanos: 500_500_000 }),
    );
    expect(withTimeout(header(), 1_000).timeout).toEqual(
      create(DurationSchema, { seconds: 1n, nanos: 0 }),
    );
    expect(withTimeout(header(), 1_999.9999999).timeout).toEqual(
      create(DurationSchema, { seconds: 2n, nanos: 0 }),
    );
  });
});

describe('the time a call has left', () => {
  it('is what its timeout is less what was spent', () => {
    expect(withTimeLeft(header(10_000), 3_000)?.timeout).toEqual(
      create(DurationSchema, { seconds: 7n, nanos: 0 }),
    );
    expect(withTimeLeft(header(10_000), 3_500.5)?.timeout).toEqual(
      create(DurationSchema, { seconds: 6n, nanos: 499_500_000 }),
    );
  });

  it('is nothing once none is left', () => {
    expect(withTimeLeft(header(10_000), 10_000)).toBeUndefined();
    expect(withTimeLeft(header(10_000), 12_000)).toBeUndefined();
  });

  it('is the header itself where the call names no timeout', () => {
    const named = header();
    expect(withTimeLeft(named, 99_999)).toBe(named);
  });
});
