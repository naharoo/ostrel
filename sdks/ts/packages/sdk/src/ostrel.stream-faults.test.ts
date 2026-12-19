import { describe, expect, it } from 'vitest';

import { bounded } from './testing/bounded.js';
import { accepted, completed, ended, serverFrame } from './testing/frames.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import {
  acceptedStreaming,
  containing,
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
    node.write(ended(OutcomeCode.RESPONDER_FAILED));
    const iterator = stream[Symbol.asyncIterator]();
    expect((await bounded('the end', iterator.next())).done).toBe(true);

    await iterator.return?.();

    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: { code: 'RESPONDER_FAILED' },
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
    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: { code: 'STREAM_INTERRUPTED', executed: 'unknown' },
    });
  });
});

describe('a streaming call whose stream breaks the protocol before the call is accepted', () => {
  it('ends in a violation where the call completes OK first', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    await serving(w.peer, endedOk());

    expect(await bounded('the id', stream.callId())).toBeUndefined();
    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: {
        code: 'INTERNAL',
        detail:
          "the gateway broke the call protocol: the call's stream completed the call before Ostrel accepted it",
      },
    });
  });
});

describe('a streaming call whose acceptance is not one', () => {
  it('ends in a violation before it is accepted where the call id is no call id', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    await serving(w.peer, acceptedStreaming({ callId: 'not-a-call' }));

    expect(await bounded('the id', stream.callId())).toBeUndefined();
    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: {
        code: 'INTERNAL',
        detail: containing('the gateway broke the call protocol'),
      },
    });
  });
});

describe('a streaming call whose node says the call moved', () => {
  it('ends interrupted, as a streaming call is never recovered, naming the move', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.requestStream(watchOp, itemMessage('r'));
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(movedFrame('drain'));

    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: {
        code: 'STREAM_INTERRUPTED',
        executed: 'unknown',
        detail:
          "the call's stream broke, and a streaming call is never recovered: the node serving the call moved it elsewhere: drain",
      },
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
    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: {
        executed: 'unknown',
        detail: containing('the result the responder sent cannot be read'),
      },
    });
  });

  it('answers a stream-request whose response cannot be decoded as unreadable, with the execution the node said', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.streamRequest(syncOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(completed(GARBAGE));

    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: {
        executed: 'yes',
        detail: containing('the result the responder sent cannot be read'),
      },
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

    expect(await bounded('the result', stream.result())).toMatchObject({
      ok: false,
      failure: {
        executed: 'yes',
        detail: containing('the result the responder sent cannot be read'),
      },
    });
  });
});
