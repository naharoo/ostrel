import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import type { CallOptions } from './ops.js';
import { streamRequestOp } from './ops.js';
import { ProtocolViolation, StreamBroken } from './outcome.js';
import { StreamSendError } from './streams.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, completed, ended } from './testing/frames.js';
import {
  brokeBeforeAccepted,
  ostrelFailure,
  protocolBroken,
  streamLost,
  thrownFailure,
} from './testing/failures.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import {
  acceptedStreaming,
  refusal,
  creditsFrame,
  itemBytes,
  itemFrame,
  itemMessage,
  nextClientFrame,
  responseBytes,
} from './testing/stream-frames.js';
import {
  ERRORS,
  SYNC,
  answeringCancel,
  serving,
  streamWorld,
  syncOp,
} from './testing/stream-world.js';
import {
  CallStatusSchema,
  CancelCallSchema,
  CancelRequestSchema,
  Executed,
  GetCallRequestSchema,
  HalfCloseSchema,
  OutcomeCode,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

async function sentItems(
  node: Parameters<typeof nextClientFrame>[0],
  count: number,
): Promise<{ seq: bigint; name: string }[]> {
  const items: { seq: bigint; name: string }[] = [];
  while (items.length < count) {
    const { frame } = await bounded('an item', nextClientFrame(node));
    if (frame.case !== 'item') {
      throw new Error(`the caller wrote ${String(frame.case)}, not an item`);
    }
    items.push({
      seq: frame.value.seq,
      name: fromBinary(GetCallRequestSchema, frame.value.payload).callId,
    });
  }
  return items;
}

describe('a stream-request that is opened', () => {
  it('lists the streams capability and carries no payload in its header where no first item is named', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp, { timeoutMs: 9_000 });

    const served = await serving(w.peer, acceptedStreaming());

    expect(served.stream.headers['ostrel-capabilities']).toBe('streams');
    expect(served.header).toMatchObject({ op: SYNC, initialCredits: 0 });
    expect(served.header.payload).toBeUndefined();
    expect(served.header.timeout).toEqual(create(DurationSchema, { seconds: 9n }));
    expect(await bounded('the call id', stream.callId())).toBe(CALL_ID);
  });

  it('carries the first item in its header, which is item one and costs the grant of one item and its bytes', async () => {
    const w = await streamWorld();
    const first = itemMessage('first');
    const stream = w.ostrel.streamRequest(syncOp, undefined, first);
    const served = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 2, upCreditBytes: itemBytes('first').length + 8 }),
    );

    expect(Array.from(toBinary(GetCallRequestSchema, first))).toEqual(
      Array.from(served.header.payload ?? []),
    );
    await bounded('the second item', stream.send(itemMessage('b')));
    let third = false;
    const sending = stream.send(itemMessage('c')).then(() => {
      third = true;
    });
    const [second] = await sentItems(served.stream, 1);
    expect(second).toEqual({ seq: 2n, name: 'b' });
    expect(third).toBe(false);

    served.stream.write(creditsFrame(1, 8));
    await bounded('the third item', sending);
    expect(await sentItems(served.stream, 1)).toEqual([{ seq: 3n, name: 'c' }]);
  });
});

describe('the items of a stream-request', () => {
  it('are numbered from one and written while the grant covers them', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 2, upCreditBytes: 100 }),
    );

    await bounded('the first', stream.send(itemMessage('a')));
    await bounded('the second', stream.send(itemMessage('b')));

    expect(await sentItems(node, 2)).toEqual([
      { seq: 1n, name: 'a' },
      { seq: 2n, name: 'b' },
    ]);
  });

  it('wait for credit where the grant is used, and are written once more arrives', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 1, upCreditBytes: 100 }),
    );
    await bounded('the first', stream.send(itemMessage('a')));
    let settled = false;
    const second = stream.send(itemMessage('b')).then(() => {
      settled = true;
    });
    expect(await sentItems(node, 1)).toEqual([{ seq: 1n, name: 'a' }]);
    expect(settled).toBe(false);
    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);

    node.write(creditsFrame(1, 0));
    node.write(creditsFrame(0, 100));
    await bounded('the second', second);

    expect(await sentItems(node, 1)).toEqual([{ seq: 2n, name: 'b' }]);
  });

  it('wait for bytes where the items are there, and for items where the bytes are', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const bytes = itemBytes('abcd').length;
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 5, upCreditBytes: bytes + 1 }),
    );
    await bounded('the first', stream.send(itemMessage('abcd')));
    let settled = false;
    const second = stream.send(itemMessage('wxyz')).then(() => {
      settled = true;
    });
    await sentItems(node, 1);
    expect(settled).toBe(false);

    node.write(creditsFrame(0, bytes));
    await bounded('the bytes', second);

    expect(await sentItems(node, 1)).toEqual([{ seq: 2n, name: 'wxyz' }]);
  });

  it('are refused where one is larger than the window, and it takes neither credit nor a number', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const bytes = itemBytes('abcd').length;
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 1, upCreditBytes: bytes - 1 }),
    );

    await expect(stream.send(itemMessage('abcd'))).rejects.toEqual(
      StreamSendError.largerThanTheWindow(bytes, bytes - 1),
    );
    await bounded('a small one', stream.send(itemMessage('a')));

    expect(await sentItems(node, 1)).toEqual([{ seq: 1n, name: 'a' }]);
  });

  it('are refused after the sender was closed, with the exact error', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    await serving(w.peer, acceptedStreaming({ upCredits: 1, upCreditBytes: 100 }));
    await bounded('the close', stream.close());

    await expect(stream.send(itemMessage('a'))).rejects.toEqual(StreamSendError.closed());
    await expect(stream.close()).rejects.toEqual(StreamSendError.closed());
  });
});

describe('the half-close of a stream-request', () => {
  it('numbers one past the last item sent, and needs no credit', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 2, upCreditBytes: 100 }),
    );
    await stream.send(itemMessage('a'));
    await stream.send(itemMessage('b'));

    await bounded('the close', stream.close());

    await sentItems(node, 2);
    const { frame } = await bounded('the half-close', nextClientFrame(node));
    expect(frame).toEqual({ case: 'halfClose', value: create(HalfCloseSchema, { seq: 3n }) });
  });

  it('is written at once where the grant is used up', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    await bounded('the close', stream.close());

    expect((await bounded('the half-close', nextClientFrame(node))).frame).toEqual({
      case: 'halfClose',
      value: create(HalfCloseSchema, { seq: 1n }),
    });
  });
});

describe('the response of a stream-request', () => {
  it('is what the call ended with, decoded as the op answers', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    await stream.close();

    node.write(completed(responseBytes('digest')));

    const result = await bounded('the result', stream.result());
    expect(result).toEqual({ ok: true, value: create(CallStatusSchema, { callId: 'digest' }) });
  });

  it('is the failure, with the execution the node decided, where the call ended so', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp, { throwOnError: false });
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(ended(OutcomeCode.RESPONDER_FAILED, { executed: Executed.YES }));

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'yes' }),
    });
  });

  it('is thrown where the caller asked for errors to be thrown', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp, { throwOnError: true });
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(ended(OutcomeCode.RESPONDER_FAILED, { executed: WireExecuted.UNKNOWN }));

    expect(await thrownFailure(bounded('the result', stream.result()))).toEqual(
      ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'unknown' }),
    );
  });

  it('may come before the caller closed, and a send then fails because the call has ended', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(completed(responseBytes('early')));
    await bounded('the result', stream.result());

    await expect(stream.send(itemMessage('a'))).rejects.toEqual(StreamSendError.ended());
    await expect(stream.close()).rejects.toEqual(StreamSendError.ended());
  });

  it('wakes a send that waits for credit with the end of the call', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    const waiting = stream.send(itemMessage('a'));
    const rejection = expect(waiting).rejects.toEqual(StreamSendError.ended());

    node.write(ended(OutcomeCode.CANCELLED, { executed: WireExecuted.UNKNOWN }));

    await bounded('the send', rejection);
  });

  it('ends in a protocol violation where the node sends an item to a stream-request', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(itemFrame(1, itemBytes('a')));

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: protocolBroken(ProtocolViolation.unexpectedFrame('an item')),
    });
  });

  it('ends interrupted where the stream breaks, once, and is never attached to again', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.finish(0);

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.closed()),
    });
    expect(w.peer.streamsReceived).toBe(1);
  });
});

describe('a stream-request that is cancelled', () => {
  it('asks Ostrel to stop the call by its id with the reason, and ends with what the node decided', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    await bounded('the call id', stream.callId());

    const cancelling = stream.cancel('stop');
    const request = await answeringCancel(w.peer, SYNC);
    await bounded('the cancel', cancelling);
    node.write(ended(OutcomeCode.CANCELLED, { executed: WireExecuted.UNKNOWN }));

    expect(request).toEqual(
      create(CancelRequestSchema, { selector: { case: 'callId', value: CALL_ID }, reason: 'stop' }),
    );
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'CANCELLED', executed: 'unknown' }),
    });
  });
});

describe('a stream-request that is not accepted', () => {
  it('is accepted even where the headers, the accepted frame and a failing status come in one write', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const node = await bounded('the stream', w.peer.nextStream());

    node.answerAtOnce([acceptedStreaming()], 14, 'draining');

    expect(await bounded('the call id', stream.callId())).toBe(CALL_ID);
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.rpc('UNAVAILABLE', 'draining')),
    });
  });

  it('is refused with the execution unknown where the node refuses the rpc, and sent once', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const node = await bounded('the stream', w.peer.nextStream());

    node.trailersOnly(14, 'draining');

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: brokeBeforeAccepted(StreamBroken.rpc('UNAVAILABLE', 'draining')),
    });
    await expect(stream.send(itemMessage('a'))).rejects.toEqual(StreamSendError.ended());
    expect(w.peer.streamsReceived).toBe(1);
  });

  it('is never proven never written, however the connection failed', async () => {
    const w = await streamWorld();
    w.failDials(5);
    const stream = w.ostrel.streamRequest(syncOp);

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: brokeBeforeAccepted(
        StreamBroken.rpc('UNAVAILABLE', 'the node could not be reached'),
      ),
    });
    expect(w.dialed.count).toBe(1);
  });
});

describe('the options of a stream-request', () => {
  it.each<readonly [string, CallOptions, string]>([
    [
      'a timeout of no time',
      { timeoutMs: 0 },
      refusal(
        'the timeout of the call is not valid: a call timeout must be longer than no time at all',
      ),
    ],
    [
      'a metadata name that cannot be sent',
      { metadata: { 'Bad Name': 'v' } },
      refusal('the metadata name of the call is not valid: a metadata name must be lowercase'),
    ],
    [
      'a progress observer',
      { onProgress: () => undefined },
      refusal(
        `a progress observer cannot be given: a streaming call of \`${SYNC}\` reports no progress`,
      ),
    ],
  ])('refuse %s as INVALID_ARGUMENT with nothing written', async (_what, options, detail) => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp, options);

    expect(await bounded('the result', stream.result())).toEqual({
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
    await expect(stream.send(itemMessage('a'))).rejects.toEqual(StreamSendError.ended());
  });

  it('refuse a first item whose key field is empty, and accept a call with no first item', async () => {
    const keyed = streamRequestOp({
      id: SYNC,
      contentHash: 'sha256:abc',
      requestType: 'ostrel.gateway.v1.GetCallRequest',
      request: GetCallRequestSchema,
      response: CallStatusSchema,
      errors: ERRORS,
      keying: 'request',
      keyField: { path: 'call_id', isEmpty: (request) => request.callId === '' },
    });
    const w = await streamWorld();

    const refused = w.ostrel.streamRequest(keyed, undefined, itemMessage(''));
    const accepted = w.ostrel.streamRequest(keyed);

    expect(await bounded('the refusal', refused.result())).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'REJECTED',
        rejectReason: 'INVALID_ARGUMENT',
        executed: 'no',
        detail: refusal(`the idempotency key field \`call_id\` of \`${SYNC}\` is empty`),
        interruption: { kind: 'invalid_request', cause: undefined },
      }),
    });
    const served = await serving(w.peer, acceptedStreaming());
    expect(served.header.payload).toBeUndefined();
    expect(await bounded('the call id', accepted.callId())).toBe(CALL_ID);
  });
});

describe('the sender of a stream-request that is given up', () => {
  const DROPPED = 'the sender was dropped before it was closed';

  it('cancels the call with a cancel frame, which Rust writes where its sender is dropped before it was closed', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    await bounded('the abandon', stream.abandonSender());

    const { frame } = await bounded('the cancel', nextClientFrame(node));
    expect(frame).toEqual({ case: 'cancel', value: create(CancelCallSchema, { reason: DROPPED }) });
  });

  it('writes nothing where the sender was closed, and the first frame the node reads after the close is the half-close', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    await bounded('the close', stream.close());
    expect((await bounded('the half-close', nextClientFrame(node))).frame.case).toBe('halfClose');

    await bounded('the abandon', stream.abandonSender());

    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
  });

  it('writes nothing where the call has ended', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(completed(responseBytes('done')));
    node.finish(0);
    await bounded('the end', stream.result());

    await bounded('the abandon', stream.abandonSender());

    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
  });
});

describe('the cancel of a stream-request', () => {
  it('answers where the call stands, as the node said it', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    await serving(w.peer, acceptedStreaming());
    await bounded('the call id', stream.callId());

    const cancelling = stream.cancel('stop');
    await answeringCancel(w.peer, SYNC);

    expect(await bounded('the cancel', cancelling)).toEqual({
      callId: CALL_ID,
      op: SYNC,
      state: 'RUNNING',
      cancelRequested: false,
      deadlineMs: undefined,
      completion: undefined,
    });
  });

  it('answers nothing where the call was never accepted, as there was no call to stop', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    (await bounded('the stream', w.peer.nextStream())).trailersOnly(5, 'no node');

    expect(await bounded('the cancel', stream.cancel('stop'))).toBeUndefined();
  });

  it('writes nothing where the call has ended and the node has not closed its stream yet', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(completed(responseBytes('done')));
    await bounded('the end', stream.result());

    await bounded('the abandon', stream.abandonSender());

    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
  });
});
