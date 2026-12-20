import { create } from '@bufbuild/protobuf';
import { timestampFromMs } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';

import { acceptedOf, progressOf, readFrame, readOf, type Read } from './conversation.js';
import { ProtocolViolation, StreamBroken } from './outcome.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, accepted, completed, progress, serverFrame } from './testing/frames.js';
import { cleanAfterEach, rig } from './testing/gateway-rig.js';
import {
  CallHeaderSchema,
  AcceptedSchema,
  InvokeServerFrameSchema,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { StreamEnded } from './wire/call-stream.js';
import { waits } from './time.js';
import type { PeerStream } from './testing/scripted-peer.js';
import type { CallStream } from './wire/call-stream.js';

cleanAfterEach();

async function opened(): Promise<{
  stream: CallStream;
  arrived: PeerStream;
  manual: import('./testing/manual-time.js').ManualTime;
}> {
  const { gateway, peer, manual } = await rig();
  const opening = gateway.invoke(
    create(CallHeaderSchema, { op: 'acme.orders.v1.Orders/Create' }),
    'result',
  );
  const arrived = await bounded('the stream', peer.nextStream());
  arrived.open();
  const { stream } = await bounded('the stream', opening);
  return { stream, arrived, manual };
}

async function reading(frame: Uint8Array): Promise<Read> {
  const { stream, arrived } = await opened();
  arrived.write(frame);
  return bounded('the frame', readFrame(stream));
}

async function endedBy(frame: Uint8Array): Promise<unknown> {
  const { stream, arrived } = await opened();
  arrived.write(frame);
  return bounded(
    'the frame',
    readFrame(stream).catch((error: unknown) => (error as StreamEnded).ended),
  );
}

describe('the call Ostrel accepted', () => {
  it('is the call, its deadline and what the node said of it', async () => {
    const read = await reading(
      accepted({ deadlineMs: 1_700_000_000_500, attached: true, keepaliveMs: 5_000 }),
    );
    expect(read).toEqual({
      kind: 'accepted',
      call: {
        callId: CALL_ID,
        deadlineMs: 1_700_000_000_500,
        attached: true,
        deprecated: false,
        keepaliveMs: 5_000,
      },
    });
  });

  it.each([
    [undefined, 30_000],
    [0, 30_000],
    [500, 1_000],
    [1_000, 1_000],
    [3_600_000, 3_600_000],
    [7_200_000, 3_600_000],
  ])(
    'keeps the keepalive the node names, %s ms, between the shortest and the longest: %s',
    async (named, kept) => {
      const read = await reading(accepted(named === undefined ? {} : { keepaliveMs: named }));
      expect(read).toEqual({
        kind: 'accepted',
        call: {
          callId: CALL_ID,
          deadlineMs: 4_000_000_000_000,
          attached: false,
          deprecated: false,
          keepaliveMs: kept,
        },
      });
    },
  );

  it('is marked deprecated when the node says the op is', async () => {
    const frame = serverFrame({
      frame: {
        case: 'accepted',
        value: { callId: CALL_ID, deprecated: true, deadline: timestampFromMs(4_000_000_000_000) },
      },
    });
    expect(await reading(frame)).toEqual({
      kind: 'accepted',
      call: {
        callId: CALL_ID,
        deadlineMs: 4_000_000_000_000,
        attached: false,
        deprecated: true,
        keepaliveMs: 30_000,
      },
    });
  });

  it('makes the stream wait for the keepalive the node named, three of them', async () => {
    const { stream, arrived, manual } = await opened();
    arrived.write(accepted({ keepaliveMs: 2_000 }));
    await bounded('the accepted call', readFrame(stream));
    const next = readFrame(stream).catch((error: unknown) => (error as StreamEnded).ended);
    await bounded('the silence to be asleep', manual.untilDue(waits.keepaliveSilence, [6_000]));
    manual.advance(6_000);
    expect(await bounded('the end', next)).toEqual({ broken: StreamBroken.silent(6_000) });
  });

  it('is a violation where the id is no call id', async () => {
    expect(await endedBy(accepted({ callId: 'nope' }))).toEqual({
      violation: ProtocolViolation.acceptedNotACallId('nope'),
    });
  });

  it('is a violation where it names no deadline', async () => {
    const frame = serverFrame({ frame: { case: 'accepted', value: { callId: CALL_ID } } });
    expect(await endedBy(frame)).toEqual({
      violation: ProtocolViolation.acceptedWithoutDeadline(),
    });
  });

  it('is a violation where the deadline is no time', () => {
    const far = create(AcceptedSchema, {
      callId: CALL_ID,
      deadline: { seconds: 9_000_000_000_000n, nanos: 0 },
    });
    expect(() => acceptedOf(far)).toThrow(ProtocolViolation.acceptedDeadlineNotATime());
  });
});

describe('the progress of a call', () => {
  it.each([
    [undefined, 'starting'],
    [0, ''],
    [100, 'done'],
  ])('is the report the responder made, %s percent: %j', async (percent, message) => {
    expect(await reading(progress(percent, message))).toEqual({
      kind: 'progress',
      report: { percent, message, atMs: undefined },
    });
  });

  it('carries when the node recorded it', async () => {
    const frame = serverFrame({
      frame: {
        case: 'progress',
        value: { message: 'x', at: { seconds: 1_700_000_000n, nanos: 500_000_000 } },
      },
    });
    expect(await reading(frame)).toEqual({
      kind: 'progress',
      report: { percent: undefined, message: 'x', atMs: 1_700_000_000_500 },
    });
  });

  it('is a violation above a hundred percent', async () => {
    expect(await endedBy(progress(101, 'x'))).toEqual({
      violation: ProtocolViolation.progressOutOfRange(101),
    });
    expect(() => progressOf({ percent: 101, message: '' } as never)).toThrow(
      ProtocolViolation.progressOutOfRange(101),
    );
  });
});

describe('a frame that carries nothing', () => {
  it('is a violation, whatever stream it came from', () => {
    expect(() =>
      readOf(create(InvokeServerFrameSchema, {}), { keepaliveEveryMs: () => undefined }),
    ).toThrow(new StreamEnded({ violation: ProtocolViolation.emptyFrame() }));
  });
});

describe('the end of a call', () => {
  it('is how the call ended', async () => {
    const read = await reading(completed(Uint8Array.from([7])));
    expect(read).toEqual({
      kind: 'completed',
      completion: { kind: 'response', payload: Buffer.from([7]), executed: 'yes' },
    });
  });
});

describe('a frame a request-response call is not sent', () => {
  it('is a branch, which the caller that follows the result leaves to the one that follows branches', async () => {
    expect(
      await reading(serverFrame({ frame: { case: 'branch', value: { group: 'g' } } })),
    ).toEqual({ kind: 'branch' });
  });

  it.each([
    ['item', serverFrame({ frame: { case: 'item', value: {} } }), 'an item'],
    ['credits', serverFrame({ frame: { case: 'credits', value: {} } }), 'credits'],
  ] as const)('is %s, a violation', async (_name, frame, kind) => {
    expect(await endedBy(frame)).toEqual({ violation: ProtocolViolation.unexpectedFrame(kind) });
  });

  it('is a moved call, which breaks the stream', async () => {
    const frame = serverFrame({ frame: { case: 'moved', value: { reason: 'draining' } } });
    expect(await endedBy(frame)).toEqual({ broken: StreamBroken.moved('draining') });
  });
});
