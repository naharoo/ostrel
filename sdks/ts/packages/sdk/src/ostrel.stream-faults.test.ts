import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import { ProtocolViolation, StreamBroken } from './outcome.js';
import { bounded } from './testing/bounded.js';
import { accepted, completed, ended, serverFrame } from './testing/frames.js';
import { ostrelFailure, protocolBroken, streamLost, unreadable } from './testing/failures.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import {
  acceptedStreaming,
  endedOk,
  itemBytes,
  itemFrame,
  itemMessage,
  movedFrame,
} from './testing/stream-frames.js';
import { drain, serving, streamWorld, syncOp, watchOp } from './testing/stream-world.js';
import { Executed, OutcomeCode } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const GARBAGE = new Uint8Array([0xff, 0xff, 0xff]);

describe('a request stream that its consumer stops reading', () => {
  it('keeps how the call ended where the call had ended already', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(ended(OutcomeCode.RESPONDER_FAILED, { executed: WireExecuted.UNKNOWN }));
    const iterator = stream[Symbol.asyncIterator]();
    expect((await bounded('the end', iterator.next())).done).toBe(true);

    await iterator.return?.();

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'unknown' }),
    });
  });

  it('is closed at once where the call is not accepted yet, and is never accepted', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const arrived = await bounded('the stream', w.peer.nextStream());
    await stream[Symbol.asyncIterator]().return?.();
    arrived.open();
    arrived.write(acceptedStreaming());

    expect(await bounded('the id', stream.callId())).toBeUndefined();
    expect(await bounded('the reset', arrived.closed)).toEqual({ rstCode: 8 });
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.abandoned()),
    });
  });
});

describe('a streaming call whose stream breaks the protocol before the call is accepted', () => {
  it('ends in a violation where the call completes OK first', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    await serving(w.peer, endedOk());

    expect(await bounded('the id', stream.callId())).toBeUndefined();
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: protocolBroken(ProtocolViolation.completedBeforeAccepted()),
    });
  });
});

describe('a streaming call whose acceptance is not one', () => {
  it('ends in a violation before it is accepted where the call id is no call id', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    await serving(w.peer, acceptedStreaming({ callId: 'not-a-call' }));

    expect(await bounded('the id', stream.callId())).toBeUndefined();
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: protocolBroken(ProtocolViolation.acceptedNotACallId('not-a-call')),
    });
  });
});

describe('a streaming call whose node says the call moved', () => {
  it('ends interrupted, as a streaming call is never recovered, naming the move', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(movedFrame('drain'));

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.moved('drain')),
    });
  });
});

describe('a streaming call whose payloads cannot be read', () => {
  it('ends interrupted where an item cannot be decoded, with the execution unknown', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(itemFrame(1, itemBytes('a')));
    node.write(itemFrame(2, GARBAGE));

    expect((await bounded('the items', drain(stream))).map((item) => item.callId)).toEqual(['a']);
    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: unreadable('unknown'),
    });
  });

  it('answers a stream-request whose response cannot be decoded as unreadable, with the execution the node said', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(completed(GARBAGE));

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: unreadable('yes'),
    });
  });

  it('answers a declared error whose payload cannot be decoded as unreadable, with the execution the node said', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, accepted());
    node.write(
      serverFrame({
        frame: {
          case: 'final',
          value: {
            outcome: {
              code: OutcomeCode.APP_ERROR,
              executed: Executed.YES,
              appError: { type: 'acme.Gone', payload: GARBAGE, retryable: false, message: '' },
            },
          },
        },
      }),
    );

    expect(await bounded('the result', stream.result())).toEqual({
      ok: false,
      failure: unreadable('yes'),
    });
  });
});
