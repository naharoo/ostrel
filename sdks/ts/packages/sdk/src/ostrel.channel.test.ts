import { create, fromBinary } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import type { CallOptions } from './ops.js';
import { StreamBroken } from './outcome.js';
import { StreamSendError } from './streams.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, ended } from './testing/frames.js';
import { ostrelFailure, streamLost } from './testing/failures.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import {
  acceptedStreaming,
  refusal,
  creditsFrame,
  endedOk,
  itemBytes,
  itemFrame,
  itemMessage,
  nextClientFrame,
} from './testing/stream-frames.js';
import {
  CHAT,
  answeringCancel,
  chatOp,
  drain,
  serving,
  streamWorld,
} from './testing/stream-world.js';
import {
  CancelCallSchema,
  CancelRequestSchema,
  CreditsSchema,
  GetCallRequestSchema,
  ItemSchema,
  OutcomeCode,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const names = (items: readonly { callId: string }[]): string[] => items.map((item) => item.callId);

describe('a channel that is opened', () => {
  it('lists the streams capability, carries no payload without a first item and carries it with one', async () => {
    const w = await streamWorld();
    const bare = w.ostrel.channel(chatOp);
    const served = await serving(w.peer, acceptedStreaming());
    expect(served.stream.headers['ostrel-capabilities']).toBe('streams');
    expect(served.header).toMatchObject({ op: CHAT, initialCredits: 0 });
    expect(served.header.payload).toBeUndefined();
    expect(await bounded('the call id', bare.callId())).toBe(CALL_ID);

    w.ostrel.channel(chatOp, { timeoutMs: 3_000 }, itemMessage('hello'));
    const second = await serving(w.peer, acceptedStreaming({ upCredits: 1, upCreditBytes: 50 }));

    expect(fromBinary(GetCallRequestSchema, second.header.payload ?? new Uint8Array()).callId).toBe(
      'hello',
    );
    expect(second.header.timeout).toEqual(create(DurationSchema, { seconds: 3n }));
  });
});

describe('a channel', () => {
  it('reads while it writes, and closing the sender does not end the stream', async () => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 2, upCreditBytes: 100 }),
    );
    const iterator = channel[Symbol.asyncIterator]();

    await bounded('a send', channel.send(itemMessage('up1')));
    node.write(itemFrame(1, itemBytes('down1')));
    expect((await bounded('an item', iterator.next())).value).toEqual(itemMessage('down1'));
    await bounded('the close', channel.close());
    node.write(itemFrame(2, itemBytes('down2')));
    expect((await bounded('an item', iterator.next())).value).toEqual(itemMessage('down2'));
    node.write(endedOk());

    expect(names(await bounded('the rest', drain(channel)))).toEqual([]);
    expect(await bounded('the result', channel.result())).toEqual({ ok: true, value: undefined });
  });

  it('grants credit for an item as the consumer takes it, before anything the caller sends after', async () => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 5, upCreditBytes: 100 }),
    );
    node.write(itemFrame(1, itemBytes('a')));
    node.write(itemFrame(2, itemBytes('bb')));
    const iterator = channel[Symbol.asyncIterator]();
    await bounded('the first', iterator.next());

    await bounded('a send', channel.send(itemMessage('up')));

    expect((await nextClientFrame(node)).frame).toEqual({
      case: 'credits',
      value: create(CreditsSchema, { items: 1, bytes: BigInt(itemBytes('a').length) }),
    });
    expect((await nextClientFrame(node)).frame).toEqual({
      case: 'item',
      value: create(ItemSchema, { seq: 1n, payload: Buffer.from(itemBytes('up')) }),
    });
  });

  it('numbers the items it sends from one, or from two after a first item, and waits for credit', async () => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp, undefined, itemMessage('hello'));
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 1, upCreditBytes: 100 }),
    );
    let settled = false;
    const sending = channel.send(itemMessage('next')).then(() => {
      settled = true;
    });
    node.write(itemFrame(1, itemBytes('r')));
    const iterator = channel[Symbol.asyncIterator]();
    await bounded('the item', iterator.next());
    expect((await nextClientFrame(node)).frame.case).toBe('credits');
    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
    expect(settled).toBe(false);

    node.write(creditsFrame(1, 0));
    await bounded('the send', sending);

    expect((await nextClientFrame(node)).frame).toEqual({
      case: 'item',
      value: create(ItemSchema, { seq: 2n, payload: Buffer.from(itemBytes('next')) }),
    });
  });

  it('ends its iteration, and refuses a send, once the call ended', async () => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    node.write(ended(OutcomeCode.RESPONDER_FAILED, { executed: WireExecuted.UNKNOWN }));

    expect(await bounded('the items', drain(channel))).toEqual([]);
    expect(await bounded('the result', channel.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'unknown' }),
    });
    await expect(channel.send(itemMessage('late'))).rejects.toEqual(StreamSendError.ended());
  });

  it('closes the call stream where its consumer stops reading, and a send then fails', async () => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 1, upCreditBytes: 100 }),
    );
    node.write(itemFrame(1, itemBytes('a')));

    for await (const item of channel) {
      expect(item.callId).toBe('a');
      break;
    }

    expect(await bounded('the reset', node.closed)).toEqual({ rstCode: 8 });
    await expect(channel.send(itemMessage('late'))).rejects.toEqual(StreamSendError.ended());
  });

  it('is cancelled by the id of its call', async () => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    await bounded('the call id', channel.callId());

    const cancelling = channel.cancel();
    const request = await answeringCancel(w.peer, CHAT);
    await bounded('the cancel', cancelling);
    node.write(ended(OutcomeCode.CANCELLED, { executed: WireExecuted.UNKNOWN }));

    expect(request).toEqual(
      create(CancelRequestSchema, { selector: { case: 'callId', value: CALL_ID }, reason: '' }),
    );
    expect(await bounded('the result', channel.result())).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'CANCELLED', executed: 'unknown' }),
    });
  });

  it('is accepted even where the headers, the accepted frame and a failing status come in one write', async () => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp);
    const node = await bounded('the stream', w.peer.nextStream());

    node.answerAtOnce([acceptedStreaming()], 14, 'draining');

    expect(await bounded('the call id', channel.callId())).toBe(CALL_ID);
    expect(await bounded('the result', channel.result())).toEqual({
      ok: false,
      failure: streamLost(StreamBroken.rpc('UNAVAILABLE', 'draining')),
    });
  });

  it.each<readonly [string, CallOptions, string]>([
    [
      'a timeout of no time',
      { timeoutMs: 0 },
      refusal(
        'the timeout of the call is not valid: a call timeout must be longer than no time at all',
      ),
    ],
    [
      'a user token with whitespace',
      { onBehalfOf: 'a b' },
      refusal('the user token of the call is not valid: a user token contains whitespace'),
    ],
    [
      'a progress observer',
      { onProgress: () => undefined },
      refusal(
        `a progress observer cannot be given: a streaming call of \`${CHAT}\` reports no progress`,
      ),
    ],
  ])('refuses %s as INVALID_ARGUMENT with nothing written', async (_what, options, detail) => {
    const w = await streamWorld();
    const channel = w.ostrel.channel(chatOp, options);

    expect(await bounded('the result', channel.result())).toEqual({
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
    expect(await bounded('the items', drain(channel))).toEqual([]);
  });
});

describe('the sender of a channel that is given up', () => {
  const DROPPED = 'the sender was dropped before it was closed';

  it('cancels the call with a cancel frame, which Rust writes where its sender is dropped before it was closed', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());

    await bounded('the abandon', stream.abandonSender());

    const { frame } = await bounded('the cancel', nextClientFrame(node));
    expect(frame).toEqual({ case: 'cancel', value: create(CancelCallSchema, { reason: DROPPED }) });
  });

  it('writes nothing where the sender was closed, and the first frame the node reads after the close is the half-close', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    await bounded('the close', stream.close());
    expect((await bounded('the half-close', nextClientFrame(node))).frame.case).toBe('halfClose');

    await bounded('the abandon', stream.abandonSender());

    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
  });

  it('writes nothing where the call has ended', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(endedOk());
    node.finish(0);
    await bounded('the end', stream.result());

    await bounded('the abandon', stream.abandonSender());

    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
  });

  it('writes nothing where the call has ended and the node has not closed its stream yet', async () => {
    const w = await streamWorld();
    const stream = w.ostrel.channel(chatOp);
    const { stream: node } = await serving(w.peer, acceptedStreaming());
    node.write(endedOk());
    await bounded('the end', stream.result());

    await bounded('the abandon', stream.abandonSender());

    await bounded('the round trip', node.roundTrip());
    expect(node.unreadMessages()).toBe(0);
  });
});
