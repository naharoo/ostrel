import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import type { CallOptions } from './ops.js';
import { OstrelCallError, ProtocolViolation, StreamBroken } from './outcome.js';
import { waits } from './time.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, accepted, ended, keepalive, progress, serverFrame } from './testing/frames.js';
import {
  brokeBeforeAccepted,
  ostrelFailure,
  protocolBroken,
  streamLost,
} from './testing/failures.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import type { PeerStream } from './testing/scripted-peer.js';
import {
  acceptedStreaming,
  refusal,
  creditsFrame,
  endedOk,
  itemBytes,
  itemFrame,
  itemMessage,
  movedFrame,
  nextClientFrame,
} from './testing/stream-frames.js';
import {
  WATCH,
  answeringCancel,
  drain,
  serving,
  streamWorld,
  watchOp,
} from './testing/stream-world.js';
import {
  CancelRequestSchema,
  CreditsSchema,
  Executed,
  GetCallRequestSchema,
  OutcomeCode,
  RejectReason,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const names = (items: readonly { callId: string }[]): string[] => items.map((item) => item.callId);

describe('a request stream that is opened', () => {
  it('lists only the streams capability, carries the request as the payload and asks for the policy window', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('request'), { timeoutMs: 5_000 });

    const served = await serving(w.peer, acceptedStreaming());

    expect(served.stream.headers['ostrel-capabilities']).toBe('streams');
    expect(served.stream.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Invoke');
    expect(served.header).toMatchObject({ op: WATCH, initialCredits: 0, initialCreditBytes: 0n });
    expect(fromBinary(GetCallRequestSchema, served.header.payload ?? new Uint8Array()).callId).toBe(
      'request',
    );
    expect(served.header.timeout).toEqual(create(DurationSchema, { seconds: 5n }));
    expect(await bounded('the call id', stream.callId())).toBe(CALL_ID);
  });
});

describe('the items of a request stream', () => {
  it('are yielded in the order the responder sent them, and the stream ends when the call ends OK', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(itemFrame(1, itemBytes('a')));
    node.write(itemFrame(2, itemBytes('b')));
    node.write(endedOk());

    expect(names(await bounded('the items', drain(stream)))).toEqual(['a', 'b']);
    expect(await bounded('the result', stream.result())).toEqual({ ok: true, value: undefined });
  });

  it('are all yielded before the failure that ended the call is reported', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(itemFrame(1, itemBytes('a')));
    node.write(itemFrame(2, itemBytes('b')));
    node.write(ended(OutcomeCode.RESPONDER_FAILED, { executed: WireExecuted.UNKNOWN }));

    expect(names(await bounded('the items', drain(stream)))).toEqual(['a', 'b']);
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'unknown' }),
    });
  });

  it('are yielded and then the end is thrown, where the caller asked for errors to be thrown', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'), { throwOnError: true });
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(itemFrame(1, itemBytes('a')));
    node.write(ended(OutcomeCode.RESPONDER_FAILED, { executed: WireExecuted.UNKNOWN }));
    const taken: string[] = [];

    const draining = (async () => {
      for await (const item of stream) {
        taken.push(item.callId);
      }
    })();

    await expect(bounded('the end', draining)).rejects.toBeInstanceOf(OstrelCallError);
    expect(taken).toEqual(['a']);
    await expect(bounded('the result', stream.result())).rejects.toBeInstanceOf(OstrelCallError);
  });

  it('end with the error the op declares, decoded, once the items before it were yielded', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(itemFrame(1, itemBytes('a')));
    node.write(
      serverFrame({
        frame: {
          case: 'final',
          value: {
            outcome: {
              code: OutcomeCode.APP_ERROR,
              executed: Executed.UNKNOWN,
              appError: {
                type: 'acme.Gone',
                payload: toBinary(GetCallRequestSchema, itemMessage('gone')),
                retryable: false,
                message: 'gone',
              },
            },
          },
        },
      }),
    );

    expect(names(await bounded('the items', drain(stream)))).toEqual(['a']);
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: {
        kind: 'declared',
        error: itemMessage('gone'),
        message: 'gone',
        retryable: false,
        executed: 'unknown',
      },
    });
  });

  it('end the call in a protocol violation where its OK end carries a payload', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(
      serverFrame({
        frame: {
          case: 'final',
          value: {
            payload: new Uint8Array([1]),
            outcome: { code: OutcomeCode.OK, executed: Executed.UNKNOWN },
          },
        },
      }),
    );

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: protocolBroken(ProtocolViolation.payloadOnAStreamEnd()),
    });
  });

  it('end the call as the sdk reads a deadline the node decided', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'), { timeoutMs: 1_000 });
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(ended(OutcomeCode.DEADLINE_EXCEEDED, { executed: Executed.UNKNOWN }));

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'DEADLINE_EXCEEDED', executed: 'unknown' }),
    });
  });
});

describe('the credit of a request stream', () => {
  it('is granted to the responder as the consumer takes an item, one item and its bytes, and no sooner', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(itemFrame(1, itemBytes('a')));
    node.write(itemFrame(2, itemBytes('bb')));
    node.write(itemFrame(3, itemBytes('ccc')));
    const iterator = stream[Symbol.asyncIterator]();

    expect((await bounded('the first', iterator.next())).value).toEqual(itemMessage('a'));
    const first = await bounded('the first grant', nextClientFrame(node));
    expect(first.frame).toEqual({
      case: 'credits',
      value: create(CreditsSchema, { items: 1, bytes: BigInt(itemBytes('a').length) }),
    });

    expect((await bounded('the second', iterator.next())).value).toEqual(itemMessage('bb'));
    const second = await bounded('the second grant', nextClientFrame(node));
    expect(second.frame).toEqual({
      case: 'credits',
      value: create(CreditsSchema, { items: 1, bytes: BigInt(itemBytes('bb').length) }),
    });
  });
});

describe('a request stream whose consumer is slow', () => {
  it('still notices a gateway that went silent, as the keepalives it counts are those of the stream and not of the consumer', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    await serving(w.peer, acceptedStreaming({ keepaliveMs: 1_000 }));
    await bounded('the silence to be timed', w.manual.untilDue(waits.keepaliveSilence, [3_000]));

    w.manual.advance(3_000);

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.silent(3_000)),
    });
  });

  it('keeps the stream open for as long as keepalives arrive', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming({ keepaliveMs: 1_000 }));
    await bounded('the silence to be timed', w.manual.untilDue(waits.keepaliveSilence, [3_000]));

    node.write(keepalive());
    w.manual.advance(2_000);
    await bounded(
      'the silence to be timed again',
      w.manual.untilDue(waits.keepaliveSilence, [5_000]),
    );
    node.write(itemFrame(1, itemBytes('a')));
    node.write(endedOk());

    expect(names(await bounded('the items', drain(stream)))).toEqual(['a']);
  });
});

describe('a consumer that stops reading a request stream', () => {
  it('closes the call stream with a cancel of the stream, and writes no cancel or detach frame', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(itemFrame(1, itemBytes('a')));
    node.write(itemFrame(2, itemBytes('b')));

    for await (const item of stream) {
      expect(item.callId).toBe('a');
      break;
    }

    expect(await bounded('the reset', node.closed)).toEqual({ rstCode: 8 });
    expect(w.peer.streamsReceived).toBe(1);
    const grant = await nextClientFrame(node);
    expect(grant.frame.case).toBe('credits');
    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.abandoned()),
    });
  });
});

describe('a request stream that is cancelled', () => {
  it('asks Ostrel to stop the call by its id with the reason, and ends with what the node decided', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    await bounded('the call id', stream.callId());

    const cancelling = stream.cancel('enough');
    const request = await answeringCancel(w.peer, WATCH);
    await bounded('the cancel', cancelling);
    node.write(ended(OutcomeCode.CANCELLED, { executed: Executed.UNKNOWN }));

    expect(request).toEqual(
      create(CancelRequestSchema, {
        selector: { case: 'callId', value: CALL_ID },
        reason: 'enough',
      }),
    );
    expect(await bounded('the items', drain(stream))).toEqual([]);
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'CANCELLED', executed: 'unknown' }),
    });
  });

  it('is refused where the reason is too long to be kept, and nothing is asked of Ostrel', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    await serving(w.peer, acceptedStreaming());
    await bounded('the call id', stream.callId());

    await expect(stream.cancel('x'.repeat(257))).rejects.toThrow(RangeError);

    expect(w.peer.streamsReceived).toBe(1);
  });

  it('asks nothing of Ostrel where the call was never accepted, there being no call to stop', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const first = await bounded('the stream', w.peer.nextStream());
    first.trailersOnly(14, 'draining');
    await bounded('the result', stream.result());

    await bounded('the cancel', stream.cancel('late'));

    expect(w.peer.streamsReceived).toBe(1);
  });
});

describe('a request stream that is broken', () => {
  it('ends interrupted, once, with the execution unknown, and is never attached to again', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(itemFrame(1, itemBytes('a')));
    node.finish(0);

    expect(names(await bounded('the items', drain(stream)))).toEqual(['a']);
    const first = await bounded('the result', stream.result());
    const second = await bounded('the result again', stream.result());

    expect(first).toEqual({ ok: false, failure: streamLost(StreamBroken.closed()) });
    expect(second).toEqual(first);
    expect(w.peer.streamsReceived).toBe(1);
  });

  it('ends interrupted where the node moves it, and is not attached to another node', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(movedFrame('draining'));

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.moved('draining')),
    });
    expect(w.peer.streamsReceived).toBe(1);
  });

  it.each([
    ['progress', progress(10, 'p'), ProtocolViolation.unexpectedFrame('progress')],
    [
      'credits, which a request stream has no up to grant',
      creditsFrame(1, 1),
      ProtocolViolation.unexpectedFrame('credits'),
    ],
    ['a second accepted', accepted(), ProtocolViolation.acceptedTwice()],
    ['an empty frame', serverFrame({}), ProtocolViolation.emptyFrame()],
  ])('ends in a protocol violation where the gateway sends %s', async (_what, frame, violation) => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(frame);

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: protocolBroken(violation),
    });
  });
});

describe('a request stream that is not accepted', () => {
  it.each<readonly [string, (node: PeerStream) => void, Record<string, unknown>]>([
    [
      'the stream closing before it',
      (node) => {
        node.finish(0);
      },
      brokeBeforeAccepted(StreamBroken.closed()),
    ],
    [
      'an item before it',
      (node) => {
        node.write(itemFrame(1, itemBytes('a')));
      },
      protocolBroken(ProtocolViolation.beforeAccepted('an item')),
    ],
    [
      'credits before it',
      (node) => {
        node.write(creditsFrame(1, 1));
      },
      protocolBroken(ProtocolViolation.beforeAccepted('credits')),
    ],
  ])(
    'is unavailable and sent once where the gateway answers %s',
    async (_what, answer, failure) => {
      const w = await streamWorld();
      const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
      const node = await bounded('the stream', w.peer.nextStream());
      node.open();

      answer(node);

      const result = await bounded('the result', stream.result());
      expect(result).toEqual({ ok: false, failure });
      expect(await bounded('the call id', stream.callId())).toBeUndefined();
      expect(w.peer.streamsReceived).toBe(1);
    },
  );

  it('is refused by the status the node gave, with the execution unknown, and sent once', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const node = await bounded('the stream', w.peer.nextStream());

    node.trailersOnly(14, 'draining');

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: brokeBeforeAccepted(StreamBroken.rpc('UNAVAILABLE', 'draining')),
    });
    expect(w.peer.streamsReceived).toBe(1);
  });

  it('ends with the outcome the node decided at admission', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const node = await bounded('the stream', w.peer.nextStream());
    node.open();

    node.write(
      ended(OutcomeCode.REJECTED, {
        executed: WireExecuted.NO,
        rejectReason: RejectReason.PERMISSION_DENIED,
      }),
    );

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'REJECTED',
        rejectReason: 'PERMISSION_DENIED',
        executed: 'no',
      }),
    });
  });

  it('is never proven never written: a connection that cannot be made still leaves the execution unknown, and is tried once', async () => {
    const w = await streamWorld();
    w.failDials(5);
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));

    const result = await bounded('the result', stream.result());

    expect(result).toEqual({
      ok: false,
      failure: brokeBeforeAccepted(
        StreamBroken.rpc('UNAVAILABLE', 'the node could not be reached'),
      ),
    });
    expect(w.dialed.count).toBe(1);
  });

  it('ends REJECTED with the execution NO where the caller has no token to send it with', async () => {
    const w = await streamWorld();
    w.tokens.failure = new Error('no token');
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'REJECTED',
        rejectReason: 'UNAUTHENTICATED',
        executed: 'no',
        detail: 'the caller has no access token: no token',
        interruption: { kind: 'unauthenticated', cause: undefined },
      }),
    });
    expect(w.peer.streamsReceived).toBe(0);
  });

  it('is accepted even where the headers, the accepted frame and a failing status come in one write', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const node = await bounded('the stream', w.peer.nextStream());

    node.answerAtOnce([acceptedStreaming()], 14, 'draining');

    expect(await bounded('the call id', stream.callId())).toBe(CALL_ID);
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.rpc('UNAVAILABLE', 'draining')),
    });
  });
});

describe('the options of a request stream', () => {
  it.each<readonly [string, CallOptions, string]>([
    [
      'a timeout of no time',
      { timeoutMs: 0 },
      refusal(
        'the timeout of the call is not valid: a call timeout must be longer than no time at all',
      ),
    ],
    [
      'an empty user token',
      { onBehalfOf: '' },
      refusal('the user token of the call is not valid: a user token is empty'),
    ],
    [
      'a metadata name that cannot be sent',
      { metadata: { 'Bad Name': 'v' } },
      refusal('the metadata name of the call is not valid: a metadata name must be lowercase'),
    ],
    [
      'a target group the op does not dispatch to',
      { targetGroup: 'g' },
      refusal(
        `a target group cannot be named: the op \`${WATCH}\` does not dispatch to a named group`,
      ),
    ],
    [
      'an idempotency key the op does not take',
      { idempotencyKey: 'k' },
      refusal(
        `an idempotency key cannot be named: the op \`${WATCH}\` does not take its key from the call's header`,
      ),
    ],
    [
      'a progress observer, which a streaming call never reports to',
      { onProgress: () => undefined },
      refusal(
        `a progress observer cannot be given: a streaming call of \`${WATCH}\` reports no progress`,
      ),
    ],
  ])('refuse %s as INVALID_ARGUMENT with nothing written', async (_what, options, detail) => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'), options);

    const result = await bounded('the result', stream.result());

    expect(result).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'REJECTED',
        rejectReason: 'INVALID_ARGUMENT',
        executed: 'no',
        detail,
        interruption: { kind: 'invalid_request', cause: undefined },
      }),
    });
    expect(w.peer.streamsReceived).toBe(0);
    expect(w.dialed.count).toBe(0);
    expect(await bounded('the items', drain(stream))).toEqual([]);
    expect(await bounded('the call id', stream.callId())).toBeUndefined();
  });
});
