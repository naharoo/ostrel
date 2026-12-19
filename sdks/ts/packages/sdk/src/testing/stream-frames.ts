import { create, toBinary } from '@bufbuild/protobuf';
import { expect } from 'vitest';
import { timestampFromMs } from '@bufbuild/protobuf/wkt';

import {
  CallStatusSchema,
  Executed,
  GetCallRequestSchema,
  InvokeClientFrameSchema,
  OutcomeCode,
  OutcomeSchema,
  type GetCallRequest,
  type InvokeClientFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { CALL_ID, decodeOf, serverFrame } from './frames.js';
import type { PeerStream } from './scripted-peer.js';

/** An accepted frame of a streaming call, with the grant of its `up` the node gave it. */
export function acceptedStreaming(
  options: {
    readonly callId?: string;
    readonly upCredits?: number;
    readonly upCreditBytes?: number;
    readonly keepaliveMs?: number;
  } = {},
): Uint8Array {
  const keepalive = options.keepaliveMs;
  return serverFrame({
    frame: {
      case: 'accepted',
      value: {
        callId: options.callId ?? CALL_ID,
        deadline: timestampFromMs(4_000_000_000_000),
        upCredits: options.upCredits ?? 0,
        upCreditBytes: BigInt(options.upCreditBytes ?? 0),
        ...(keepalive === undefined
          ? {}
          : { keepaliveInterval: { seconds: BigInt(Math.floor(keepalive / 1000)), nanos: 0 } }),
      },
    },
  });
}

/** The message a stream test sends and receives as an item: its `callId` says which item it is. */
export function itemMessage(name: string): GetCallRequest {
  return create(GetCallRequestSchema, { callId: name });
}

export function itemBytes(name: string): Uint8Array {
  return toBinary(GetCallRequestSchema, itemMessage(name));
}

/** The message a responder answers a stream-request with. */
export function responseBytes(name: string): Uint8Array {
  return toBinary(CallStatusSchema, create(CallStatusSchema, { callId: name }));
}

export function itemFrame(seq: number, payload: Uint8Array): Uint8Array {
  return serverFrame({ frame: { case: 'item', value: { seq: BigInt(seq), payload } } });
}

export function creditsFrame(items: number, bytes: number): Uint8Array {
  return serverFrame({ frame: { case: 'credits', value: { items, bytes: BigInt(bytes) } } });
}

export function movedFrame(reason: string): Uint8Array {
  return serverFrame({ frame: { case: 'moved', value: { reason } } });
}

/** An end of a streaming call that carries no payload: the call ended `OK`. */
export function endedOk(): Uint8Array {
  return serverFrame({
    frame: {
      case: 'final',
      value: { outcome: create(OutcomeSchema, { code: OutcomeCode.OK, executed: Executed.YES }) },
    },
  });
}

/** The branch of a broadcast that group `group` ended with `code`. */
export function branchFrame(group: string, payload: Uint8Array, code = OutcomeCode.OK): Uint8Array {
  return serverFrame({
    frame: {
      case: 'branch',
      value: {
        group,
        payload,
        outcome: create(OutcomeSchema, { code, executed: Executed.YES }),
      },
    },
  });
}

/** The decision of a broadcast: its outcome, its payload and the branches the decision lists. */
export function decisionFrame(
  code: OutcomeCode,
  payload: Uint8Array,
  branches: readonly { group: string; payload: Uint8Array; code?: OutcomeCode }[],
): Uint8Array {
  return serverFrame({
    frame: {
      case: 'final',
      value: {
        payload,
        outcome: create(OutcomeSchema, { code, executed: Executed.YES }),
        branches: branches.map((branch) => ({
          group: branch.group,
          payload: branch.payload,
          outcome: create(OutcomeSchema, {
            code: branch.code ?? OutcomeCode.OK,
            executed: Executed.YES,
          }),
        })),
      },
    },
  });
}

export function clientFrame(bytes: Uint8Array): InvokeClientFrame {
  return decodeOf(InvokeClientFrameSchema, bytes);
}

/** The next frame the caller wrote on the stream, decoded. */
export async function nextClientFrame(stream: PeerStream): Promise<InvokeClientFrame> {
  return clientFrame(await stream.nextRequest());
}

/** The detail of a call the sdk refused before sending it, with `reason` as its cause. */
export function refusal(reason: string): string {
  return `the sdk refused the request before sending it: ${reason}`;
}

/** A matcher for a text that contains `text`, typed as the text it matches. */
export function containing(text: string): string {
  return expect.stringContaining(text) as string;
}
