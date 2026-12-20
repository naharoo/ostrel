import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { StreamBroken } from './outcome.js';
import { RawArgumentError } from './raw-call.js';
import { RawClient } from './raw.js';
import { RawBroadcast, RawStreams, specOf } from './raw-streams.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, accepted, completed, decodeOf, ended } from './testing/frames.js';
import { brokeBeforeAccepted, ostrelFailure } from './testing/failures.js';
import { cleanAfterEach, rig } from './testing/gateway-rig.js';
import {
  acceptedStreaming,
  branchFrame,
  decisionFrame,
  endedOk,
  itemFrame,
  nextClientFrame,
} from './testing/stream-frames.js';
import { answeringCancel, serving } from './testing/stream-world.js';
import {
  AttachClientFrameSchema,
  AttachHeaderSchema,
  CancelRequestSchema,
  Executed,
  HalfCloseSchema,
  ItemSchema,
  OutcomeCode,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const OP = 'acme.orders.v1.Feed/Chat';
const bytes = (text: string): Uint8Array => new TextEncoder().encode(text);
const text = (data: Uint8Array = new Uint8Array()): string => new TextDecoder().decode(data);

async function streamsWorld() {
  const rigged = await rig();
  return { ...rigged, streams: new RawStreams(rigged.gateway) };
}

function expectOpened<T>(
  opened: { readonly ok: true; readonly stream: T } | { readonly ok: false },
): T {
  if (!opened.ok) {
    throw new Error('the call was to be opened');
  }
  return opened.stream;
}

describe('a request-stream opened as raw bytes', () => {
  it('carries the payload as the bytes it is, is named by the call id it was accepted with, and hands on every item as the bytes it came in', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP, payload: bytes('abc, not a protobuf') });
    const served = await serving(w.peer, acceptedStreaming());

    const opened = await bounded('the open', opening);

    expect(served.header).toMatchObject({ op: OP, typeName: '' });
    expect(text(served.header.payload)).toBe('abc, not a protobuf');
    expect(opened).toEqual({ ok: true, callId: CALL_ID, stream: expect.anything() as object });
    const items = expectOpened(opened);
    served.stream.write(itemFrame(1, bytes('one')));
    served.stream.write(itemFrame(2, bytes('two')));
    served.stream.write(endedOk());
    const first = await bounded('the first', items.next());
    const second = await bounded('the second', items.next());
    const end = await bounded('the end', items.next());
    expect([first, second].map((step) => ('item' in step ? text(step.item) : 'ended'))).toEqual([
      'one',
      'two',
    ]);
    expect(end).toEqual({ ended: undefined });
    expect(await bounded('the end again', items.next())).toEqual({ ended: undefined });
  });

  it('is opened with no payload where the call opens without one, and with the type name the call names', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP, opening: true, requestType: 'acme.Req' });
    const served = await serving(w.peer, acceptedStreaming());
    await bounded('the open', opening);
    expect(served.header).toMatchObject({ op: OP, typeName: 'acme.Req' });
    expect(served.header.payload).toHaveLength(0);
  });

  it('answers the failure the call ended with where it was never accepted', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP });
    (await bounded('the stream', w.peer.nextStream())).trailersOnly(5, 'no node');
    expect(await bounded('the open', opening)).toEqual({
      ok: false,
      failure: brokeBeforeAccepted(StreamBroken.rpc('NOT_FOUND', 'no node')),
    });
  });

  it('ends with the error the op declares as the bytes it carried, and with the failure of the call', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP });
    const served = await serving(w.peer, acceptedStreaming());
    const items = expectOpened(await bounded('the open', opening));
    served.stream.write(
      ended(OutcomeCode.APP_ERROR, {
        executed: Executed.YES,
        appError: { type: 'acme.Busy', payload: bytes('later'), retryable: true, message: 'm' },
      }),
    );
    const step = await bounded('the end', items.next());
    expect(step).toEqual({
      ended: {
        kind: 'declared',
        type: 'acme.Busy',
        payload: bytes('later'),
        retryable: true,
        message: 'm',
        executed: 'yes',
      },
    });
  });

  it('ends as the failure of the call where Ostrel ended it with a code', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP });
    const served = await serving(w.peer, acceptedStreaming());
    const items = expectOpened(await bounded('the open', opening));
    served.stream.write(ended(OutcomeCode.CANCELLED, { executed: Executed.YES }));
    expect(await bounded('the end', items.next())).toEqual({
      ended: { kind: 'failed', failure: ostrelFailure({ code: 'CANCELLED', executed: 'yes' }) },
    });
  });

  it('is refused for an op that is none, before anything is sent', async () => {
    const w = await streamsWorld();
    await expect(w.streams.requestStream({ op: 'nope' })).rejects.toBeInstanceOf(RawArgumentError);
    expect(w.peer.streamsReceived).toBe(0);
  });
});

describe('a stream-request opened as raw bytes', () => {
  it('sends each item as the bytes it is, half-closes, and answers the response as the bytes it came in', async () => {
    const w = await streamsWorld();
    const opening = w.streams.streamRequest({ op: OP, opening: true });
    const served = await serving(w.peer, acceptedStreaming({ upCredits: 2, upCreditBytes: 100 }));
    const { sender, response } = expectOpened(await bounded('the open', opening));

    await bounded('the send', sender.send(bytes('x1')));
    await bounded('the close', sender.close());
    const item = await bounded('the item', nextClientFrame(served.stream));
    expect(item.frame).toEqual({
      case: 'item',
      value: create(ItemSchema, { seq: 1n, payload: Buffer.from(bytes('x1')) }),
    });
    expect((await bounded('the half-close', nextClientFrame(served.stream))).frame).toEqual({
      case: 'halfClose',
      value: create(HalfCloseSchema, { seq: 2n }),
    });
    served.stream.write(completed(bytes('digest')));
    expect(await bounded('the response', response.result())).toEqual({
      kind: 'response',
      payload: bytes('digest'),
    });
  });

  it('carries the first item in the header where the call names one', async () => {
    const w = await streamsWorld();
    const opening = w.streams.streamRequest({ op: OP, opening: true, firstItem: bytes('first') });
    const served = await serving(w.peer, acceptedStreaming());
    await bounded('the open', opening);
    expect(text(served.header.payload)).toBe('first');
  });

  it('cancels the call where the sender is given up, and the response is what the node decided', async () => {
    const w = await streamsWorld();
    const opening = w.streams.streamRequest({ op: OP, opening: true });
    const served = await serving(w.peer, acceptedStreaming());
    const { sender, response } = expectOpened(await bounded('the open', opening));

    await bounded('the abandon', sender.abandon());

    expect((await bounded('the cancel', nextClientFrame(served.stream))).frame.case).toBe('cancel');
    served.stream.write(ended(OutcomeCode.CANCELLED, { executed: Executed.YES }));
    expect(await bounded('the response', response.result())).toEqual({
      kind: 'failed',
      failure: ostrelFailure({ code: 'CANCELLED', executed: 'yes' }),
    });
  });
});

describe('a channel opened as raw bytes', () => {
  it('has a sender and the items the responder sends', async () => {
    const w = await streamsWorld();
    const opening = w.streams.channel({ op: OP, opening: true });
    const served = await serving(w.peer, acceptedStreaming({ upCredits: 1, upCreditBytes: 100 }));
    const { sender, items } = expectOpened(await bounded('the open', opening));

    await bounded('the send', sender.send(bytes('hi')));
    expect((await bounded('the item', nextClientFrame(served.stream))).frame.case).toBe('item');
    served.stream.write(itemFrame(1, bytes('why')));
    const step = await bounded('the item back', items.next());
    expect('item' in step && text(step.item)).toBe('why');
  });
});

describe('a broadcast started as raw bytes', () => {
  async function started() {
    const w = await streamsWorld();
    const starting = w.streams.startBroadcast({ op: OP, payload: bytes('news') });
    const served = await serving(w.peer, accepted());
    const opened = await bounded('the start', starting);
    if (!opened.ok) {
      throw new Error('the broadcast was to start');
    }
    return { w, served, broadcast: opened.broadcast };
  }

  it('yields each branch as the group that served it and the bytes it answered, and collects them with the decision', async () => {
    const { served, broadcast } = await started();
    expect(text(served.header.payload)).toBe('news');
    expect(broadcast.callId).toBe(CALL_ID);
    served.stream.write(branchFrame('east', bytes('e')));
    served.stream.write(branchFrame('west', bytes('w'), OutcomeCode.RESPONDER_FAILED));
    served.stream.write(
      decisionFrame(OutcomeCode.OK, bytes('chosen'), [
        { group: 'east', payload: bytes('e') },
        { group: 'west', payload: bytes('w'), code: OutcomeCode.RESPONDER_FAILED },
      ]),
    );

    const east = await bounded('the east', broadcast.next());
    const collected = await bounded('the collect', broadcast.collect());

    expect(east).toEqual({ group: 'east', completion: { kind: 'response', payload: bytes('e') } });
    expect(collected.outcome).toEqual({ kind: 'response', payload: bytes('chosen') });
    expect(collected.branches.map((branch) => [branch.group, branch.completion.kind])).toEqual([
      ['east', 'response'],
      ['west', 'failed'],
    ]);
  });

  it('has no next branch once the branches are read, and no failure is hidden where the decision is a failure', async () => {
    const { served, broadcast } = await started();
    served.stream.write(serverEnded(OutcomeCode.RESPONDER_FAILED, 'no group answered'));
    expect(await bounded('the end', broadcast.next())).toBeUndefined();
    const collected = await bounded('the collect', broadcast.collect());
    expect(collected.outcome).toEqual({
      kind: 'failed',
      failure: ostrelFailure({
        code: 'RESPONDER_FAILED',
        executed: 'yes',
        detail: 'no group answered',
      }),
    });
  });

  it('answers the failure of a broadcast that was never accepted', async () => {
    const w = await streamsWorld();
    const starting = w.streams.startBroadcast({ op: OP });
    (await bounded('the stream', w.peer.nextStream())).trailersOnly(5, 'no node');
    expect(await bounded('the start', starting)).toEqual({
      ok: false,
      failure: brokeBeforeAccepted(StreamBroken.rpc('NOT_FOUND', 'no node')),
    });
  });
});

function serverEnded(code: OutcomeCode, detail: string): Uint8Array {
  return ended(code, { executed: Executed.YES, detail });
}

describe('a broadcast attached to as raw bytes', () => {
  it('lists the broadcast capability and answers the running broadcast', async () => {
    const w = await streamsWorld();
    const attaching = w.streams.attachBroadcast(CALL_ID, {});
    const attach = await bounded('the attach', w.peer.nextStream());
    expect(attach.headers['ostrel-capabilities']).toBe(
      'attach,broadcast,cancel_by_key,moved,progress',
    );
    expect(decodeOf(AttachClientFrameSchema, await attach.nextRequest()).frame).toEqual({
      case: 'header',
      value: create(AttachHeaderSchema, { callId: CALL_ID }),
    });
    attach.open();
    attach.write(accepted());

    const attached = await bounded('the attach answer', attaching);

    expect(attached).toEqual({
      ok: true,
      running: true,
      broadcast: expect.any(RawBroadcast) as RawBroadcast,
    });
  });

  it('answers how the broadcast ended where it had ended already, and the failure of a refused attach', async () => {
    const w = await streamsWorld();
    const attaching = w.streams.attachBroadcast(CALL_ID, { timeoutMs: 1_000 });
    const attach = await bounded('the attach', w.peer.nextStream());
    attach.open();
    attach.write(decisionFrame(OutcomeCode.OK, bytes('chosen'), []));
    expect(await bounded('the attach answer', attaching)).toEqual({
      ok: true,
      running: false,
      collected: {
        outcome: { kind: 'response', payload: bytes('chosen') },
        branches: [],
      },
    });

    const refused = w.streams.attachBroadcast(CALL_ID, {});
    (await bounded('the stream', w.peer.nextStream())).trailersOnly(5, 'no such call');
    expect(await bounded('the refusal', refused)).toEqual({
      ok: false,
      failure: brokeBeforeAccepted(StreamBroken.rpc('NOT_FOUND', 'no such call')),
    });
  });
});

describe('the streams of a raw client', () => {
  it('are those of its own gateway', async () => {
    const rigged = await rig();
    const opening = new RawClient(rigged.gateway)
      .streams()
      .requestStream({ op: OP, opening: true });
    await serving(rigged.peer, acceptedStreaming());
    expect(await bounded('the open', opening)).toEqual({
      ok: true,
      callId: CALL_ID,
      stream: expect.anything() as object,
    });
  });
});

describe('the cancel of a raw stream', () => {
  async function cancelledAs(
    target: { cancel(reason: string): Promise<unknown> },
    w: Awaited<ReturnType<typeof streamsWorld>>,
  ) {
    const cancelling = target.cancel('stop');
    const request = await answeringCancel(w.peer, OP);
    expect(request).toEqual(
      create(CancelRequestSchema, { selector: { case: 'callId', value: CALL_ID }, reason: 'stop' }),
    );
    expect(await bounded('the cancel', cancelling)).toEqual({
      callId: CALL_ID,
      op: OP,
      state: 'RUNNING',
      cancelRequested: false,
      completion: undefined,
    });
  }

  it('asks Ostrel to stop the call of the items of a request-stream by its id, and answers where the node says it stands', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP, opening: true });
    await serving(w.peer, acceptedStreaming());
    await cancelledAs(expectOpened(await bounded('the open', opening)), w);
  });

  it('asks Ostrel to stop the call of the response of a stream-request by its id, and answers where the node says it stands', async () => {
    const w = await streamsWorld();
    const opening = w.streams.streamRequest({ op: OP, opening: true });
    await serving(w.peer, acceptedStreaming());
    await cancelledAs(expectOpened(await bounded('the open', opening)).response, w);
  });

  it('is refused as an argument, and nothing is sent, where the reason is over what the gateway keeps', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP, opening: true });
    await serving(w.peer, acceptedStreaming());
    const items = expectOpened(await bounded('the open', opening));

    await expect(items.cancel('x'.repeat(257))).rejects.toBeInstanceOf(RawArgumentError);
    expect(w.peer.streamsReceived).toBe(1);
  });
});

describe('the options of a raw streaming call', () => {
  it('are carried by the header of the call: the timeout, the user, the group and the metadata', async () => {
    const w = await streamsWorld();
    const opening = w.streams.streamRequest({
      op: OP,
      opening: true,
      timeoutMs: 20_000,
      onBehalfOf: 'user-token',
      targetGroup: 'east',
      metadata: { 'x-trace': 'abc' },
    });
    const served = await serving(w.peer, acceptedStreaming());
    await bounded('the open', opening);

    expect(served.header).toMatchObject({
      onBehalfOf: 'user-token',
      targetGroup: 'east',
      metadata: { 'x-trace': 'abc' },
      timeout: { seconds: 20n },
    });
  });
});

describe('the errors a raw op declares', () => {
  it('are read as the type and the bytes they came in, and written as they were read', () => {
    const { errors } = specOf({ op: OP });
    const read = errors.decode('acme.Busy', bytes('later'));

    expect(read).toEqual({ type: 'acme.Busy', payload: bytes('later') });
    expect(errors.encode(read ?? { type: '', payload: new Uint8Array() })).toEqual({
      typeName: 'acme.Busy',
      payload: bytes('later'),
    });
  });

  it('are kept without a message where the gateway sent none', async () => {
    const w = await streamsWorld();
    const opening = w.streams.requestStream({ op: OP });
    const served = await serving(w.peer, acceptedStreaming());
    const items = expectOpened(await bounded('the open', opening));
    served.stream.write(
      ended(OutcomeCode.APP_ERROR, {
        executed: Executed.YES,
        appError: { type: 'acme.Busy', payload: bytes('later'), retryable: false },
      }),
    );

    expect(await bounded('the end', items.next())).toEqual({
      ended: {
        kind: 'declared',
        type: 'acme.Busy',
        payload: bytes('later'),
        retryable: false,
        message: '',
        executed: 'yes',
      },
    });
  });
});
