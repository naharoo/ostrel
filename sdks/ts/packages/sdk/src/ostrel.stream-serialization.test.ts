import { toBinary, type Message } from '@bufbuild/protobuf';
import type { GenMessage } from '@bufbuild/protobuf/codegenv2';
import { describe, expect, it } from 'vitest';

import type { CallDeps } from './call.js';
import { bounded } from './testing/bounded.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import { Ostrel } from './ostrel.js';
import {
  acceptedStreaming,
  creditsFrame,
  itemMessage,
  nextClientFrame,
} from './testing/stream-frames.js';
import { DEPS, chatOp, serving, streamWorld, syncOp } from './testing/stream-world.js';
import { GetCallRequestSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const BENIGN_UNKNOWN_FIELD = [0x78, 0x01];

/** A serialiser whose second answer for one message is other, valid bytes: the encoding of a message is not canonical. */
function drifting() {
  const calls = new Map<Message, number>();
  const serialize: NonNullable<CallDeps['serialize']> = <T extends Message>(
    schema: GenMessage<T>,
    message: T,
  ): Uint8Array => {
    const times = (calls.get(message) ?? 0) + 1;
    calls.set(message, times);
    const bytes = toBinary(schema, message);
    return times === 1 ? bytes : Uint8Array.from([...bytes, ...BENIGN_UNKNOWN_FIELD]);
  };
  return { serialize, timesFor: (message: Message) => calls.get(message) ?? 0 };
}

function bytesOf(bytes: Uint8Array | undefined): number[] {
  return Array.from(bytes ?? []);
}

describe('the bytes of a streaming item', () => {
  it('are those of its one serialisation in the header, and a sending made again after a token was renewed carries them', async () => {
    const w = await streamWorld();
    const { serialize, timesFor } = drifting();
    const ostrel = new Ostrel(w.gateway, { ...DEPS, serialize });
    const first = itemMessage('first');
    const original = toBinary(GetCallRequestSchema, first);

    ostrel.streamRequest(syncOp, undefined, first);
    const refused = await bounded('the first stream', w.peer.nextStream());
    refused.trailersOnly(16, 'the token expired');
    const served = await serving(w.peer, acceptedStreaming());

    expect(w.tokens.renewals).toBe(1);
    expect(bytesOf(served.header.payload)).toEqual(Array.from(original));
    expect(timesFor(first)).toBe(1);
  });

  it('are those of the one serialisation of an item that waited for credit', async () => {
    const w = await streamWorld();
    const { serialize, timesFor } = drifting();
    const ostrel = new Ostrel(w.gateway, { ...DEPS, serialize });
    const channel = ostrel.channel(chatOp);
    const { stream: node } = await serving(
      w.peer,
      acceptedStreaming({ upCredits: 0, upCreditBytes: 100 }),
    );
    const item = itemMessage('waits');
    const sending = channel.send(item);

    await bounded('the round trip', node.roundTrip());
    node.write(creditsFrame(1, 0));
    await bounded('the send', sending);

    const frame = await bounded('the item', nextClientFrame(node));
    expect(frame.frame.case).toBe('item');
    expect(bytesOf(frame.frame.case === 'item' ? frame.frame.value.payload : undefined)).toEqual(
      Array.from(toBinary(GetCallRequestSchema, item)),
    );
    expect(timesFor(item)).toBe(1);
  });
});
