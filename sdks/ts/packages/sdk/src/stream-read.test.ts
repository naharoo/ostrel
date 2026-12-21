import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { ProtocolViolation, StreamBroken } from './outcome.js';
import { broadcastReadOf, streamReadOf } from './stream-read.js';
import { CALL_ID, accepted, decodeOf, keepalive, progress, serverFrame } from './testing/frames.js';
import { branchFrame, creditsFrame, itemFrame, movedFrame } from './testing/stream-frames.js';
import { StreamEnded } from './wire/call-stream.js';
import {
  BranchResultSchema,
  Executed,
  InvokeServerFrameSchema,
  OutcomeCode,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

const stream = { keepaliveEveryMs: () => undefined };
const frameOf = (bytes: Uint8Array) => decodeOf(InvokeServerFrameSchema, bytes);

/** What a frame that cannot be read ended the stream with. */
function endOf(read: () => unknown) {
  try {
    read();
  } catch (error) {
    if (error instanceof StreamEnded) {
      return error.ended;
    }
    throw error;
  }
  throw new Error('the frame was to end the stream');
}

describe('the frames of a streaming call', () => {
  it.each([
    ['a progress report', progress(10, 'half'), 'progress'],
    ['a branch result', branchFrame('east', new Uint8Array()), 'a branch result'],
    ['a keepalive', keepalive(), 'a keepalive'],
  ])('end the stream in a protocol violation where they carry %s', (_what, bytes, frame) => {
    expect(endOf(() => streamReadOf(frameOf(bytes), stream))).toEqual({
      violation: ProtocolViolation.unexpectedFrame(frame as 'progress'),
    });
  });

  it('end the stream in a protocol violation where they carry no frame', () => {
    expect(endOf(() => streamReadOf(frameOf(serverFrame({})), stream))).toEqual({
      violation: ProtocolViolation.emptyFrame(),
    });
  });

  it('end the stream as moved where the node says the call moved', () => {
    expect(endOf(() => streamReadOf(frameOf(movedFrame('drain')), stream))).toEqual({
      broken: StreamBroken.moved('drain'),
    });
  });

  it('are read as what they carry: the acceptance with its grant, an item, credits', () => {
    expect(streamReadOf(frameOf(accepted()), stream)).toEqual({
      kind: 'accepted',
      call: {
        callId: CALL_ID,
        deadlineMs: 4_000_000_000_000,
        attached: false,
        deprecated: false,
        keepaliveMs: 30_000,
        upCredits: 0,
        upCreditBytes: 0,
      },
    });
    expect(streamReadOf(frameOf(itemFrame(1, new Uint8Array([7]))), stream)).toEqual({
      kind: 'item',
      payload: new Uint8Array([7]),
    });
    expect(streamReadOf(frameOf(creditsFrame(2, 9)), stream)).toEqual({
      kind: 'credits',
      items: 2,
      bytes: 9,
    });
  });
});

describe('the frames of a broadcast', () => {
  it.each([
    ['an item', itemFrame(1, new Uint8Array()), 'an item'],
    ['credits', creditsFrame(1, 1), 'credits'],
    ['a keepalive', keepalive(), 'a keepalive'],
  ])('end the stream in a protocol violation where they carry %s', (_what, bytes, frame) => {
    expect(endOf(() => broadcastReadOf(frameOf(bytes), stream))).toEqual({
      violation: ProtocolViolation.unexpectedFrame(frame as 'credits'),
    });
  });

  it('end the stream in a protocol violation where they carry no frame', () => {
    expect(endOf(() => broadcastReadOf(frameOf(serverFrame({})), stream))).toEqual({
      violation: ProtocolViolation.emptyFrame(),
    });
  });

  it('end the stream as moved where the node says the call moved', () => {
    expect(endOf(() => broadcastReadOf(frameOf(movedFrame('drain')), stream))).toEqual({
      broken: StreamBroken.moved('drain'),
    });
  });

  it('are read as what they carry: the acceptance, a progress report, a branch', () => {
    expect(broadcastReadOf(frameOf(accepted()), stream)).toEqual({
      kind: 'accepted',
      call: {
        callId: CALL_ID,
        deadlineMs: 4_000_000_000_000,
        attached: false,
        deprecated: false,
        keepaliveMs: 30_000,
      },
    });
    expect(broadcastReadOf(frameOf(progress(10, 'half')), stream)).toEqual({
      kind: 'progress',
      report: { percent: 10, message: 'half', atMs: undefined },
    });
    expect(broadcastReadOf(frameOf(branchFrame('east', new Uint8Array())), stream)).toEqual({
      kind: 'branch',
      frame: create(BranchResultSchema, {
        group: 'east',
        payload: new Uint8Array(),
        outcome: { code: OutcomeCode.OK, executed: Executed.YES },
      }),
    });
  });
});
