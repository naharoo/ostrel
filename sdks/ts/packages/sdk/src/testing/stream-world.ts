import { create, fromBinary, toBinary } from '@bufbuild/protobuf';

import type { CallDeps } from '../call.js';
import { broadcastOp, channelOp, requestStreamOp, streamRequestOp } from '../ops.js';
import type { DeclaredErrors } from '../ops.js';
import { Ostrel } from '../ostrel.js';
import {
  CallState,
  CallStatusSchema,
  CancelRequestSchema,
  CancelResponseSchema,
  GetCallRequestSchema,
  type CallStatus,
  type CancelRequest,
  type GetCallRequest,
  type InvokeClientFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { bounded } from './bounded.js';
import { rig, type Rig } from './gateway-rig.js';
import type { PeerStream } from './scripted-peer.js';
import { CALL_ID } from './frames.js';
import { nextClientFrame } from './stream-frames.js';

export const DEPS: CallDeps = { generateKey: () => 'key-1', generateRequestId: () => 'request-1' };

/** The error the test ops declare. */
export const ERRORS: DeclaredErrors<GetCallRequest> = {
  decode: (typeName, payload) =>
    typeName === 'acme.Gone' ? fromBinary(GetCallRequestSchema, payload) : undefined,
  encode: (error) => ({ typeName: 'acme.Gone', payload: toBinary(GetCallRequestSchema, error) }),
};

function specOf<Res extends typeof CallStatusSchema | typeof GetCallRequestSchema>(
  id: string,
  response: Res,
) {
  return {
    id,
    contentHash: 'sha256:abc',
    requestType: 'ostrel.gateway.v1.GetCallRequest',
    request: GetCallRequestSchema,
    response,
    errors: ERRORS,
  };
}

export const WATCH = 'acme.feed.v1.Feed/Watch';
export const SYNC = 'acme.feed.v1.Feed/Sync';
export const CHAT = 'acme.feed.v1.Feed/Chat';
export const ANNOUNCE = 'acme.notices.v1.Notices/Announce';

export const watchOp = requestStreamOp<GetCallRequest, GetCallRequest, GetCallRequest>(
  specOf(WATCH, GetCallRequestSchema),
);
export const syncOp = streamRequestOp<GetCallRequest, CallStatus, GetCallRequest>(
  specOf(SYNC, CallStatusSchema),
);
export const chatOp = channelOp<GetCallRequest, GetCallRequest, GetCallRequest>(
  specOf(CHAT, GetCallRequestSchema),
);
export const announceOp = broadcastOp<GetCallRequest, CallStatus, GetCallRequest>(
  specOf(ANNOUNCE, CallStatusSchema),
);

export interface StreamWorld extends Rig {
  readonly ostrel: Ostrel;
}

export async function streamWorld(): Promise<StreamWorld> {
  const rigged = await rig();
  return { ...rigged, ostrel: new Ostrel(rigged.gateway, DEPS) };
}

/** What the node did with the stream it was handed: it answered, and read the header the caller opened it with. */
export interface Served {
  readonly stream: PeerStream;
  readonly header: NonNullable<Extract<InvokeClientFrame['frame'], { case: 'header' }>['value']>;
}

/** Takes the next stream of the peer, answers it with `first` and reads the header the call was opened with. */
export async function serving(peer: Rig['peer'], ...first: Uint8Array[]): Promise<Served> {
  const stream = await bounded('the stream', peer.nextStream());
  stream.open();
  for (const frame of first) {
    stream.write(frame);
  }
  const opened = await bounded('the header', nextClientFrame(stream));
  if (opened.frame.case !== 'header') {
    throw new Error(`the first frame of the call is ${String(opened.frame.case)}, not its header`);
  }
  return { stream, header: opened.frame.value };
}

export async function drain<T>(items: AsyncIterable<T>): Promise<T[]> {
  const taken: T[] = [];
  for await (const item of items) {
    taken.push(item);
  }
  return taken;
}

/** Answers the next rpc of the peer, which must be a `Cancel`, with a running call; answers the request it read. */
export async function answeringCancel(peer: Rig['peer'], op: string): Promise<CancelRequest> {
  const arrived = await bounded('the cancel', peer.nextStream());
  if (arrived.headers[':path'] !== '/ostrel.gateway.v1.Gateway/Cancel') {
    throw new Error(`the rpc is ${String(arrived.headers[':path'])}, not a cancel`);
  }
  const request = fromBinary(
    CancelRequestSchema,
    await bounded('the request', arrived.nextRequest()),
  );
  arrived.open();
  arrived.write(
    toBinary(
      CancelResponseSchema,
      create(CancelResponseSchema, {
        status: { callId: CALL_ID, op, state: CallState.RUNNING },
      }),
    ),
  );
  arrived.finish(0);
  return request;
}
