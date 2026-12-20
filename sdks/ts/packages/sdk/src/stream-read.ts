import { create } from '@bufbuild/protobuf';

import { acceptedOf, progressOf, type AcceptedCall, type ProgressReport } from './conversation.js';
import {
  ProtocolViolation,
  StreamBroken,
  completionOfFinal,
  type Completion,
  type FrameKind,
} from './outcome.js';
import { StreamEnded, type CallStream } from './wire/call-stream.js';
import {
  FinalSchema,
  type BranchResult,
  type InvokeServerFrame,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

/** The call Ostrel accepted for a streaming call, with the grant of the stream the caller writes. */
export interface StreamAccepted extends AcceptedCall {
  readonly upCredits: number;
  readonly upCreditBytes: number;
}

/** What one frame of a streaming call's stream told its caller. */
export type StreamRead =
  | { readonly kind: 'accepted'; readonly call: StreamAccepted }
  | { readonly kind: 'item'; readonly payload: Uint8Array }
  | { readonly kind: 'credits'; readonly items: number; readonly bytes: number }
  | { readonly kind: 'completed'; readonly completion: Completion };

/** What one frame of a broadcast's stream told its caller. */
export type BroadcastRead =
  | { readonly kind: 'accepted'; readonly call: AcceptedCall }
  | { readonly kind: 'progress'; readonly report: ProgressReport }
  | { readonly kind: 'branch'; readonly frame: BranchResult }
  | {
      readonly kind: 'decided';
      readonly completion: Completion;
      readonly branches: readonly BranchResult[];
    };

function violation(frame: FrameKind): StreamEnded {
  return new StreamEnded({ violation: ProtocolViolation.unexpectedFrame(frame) });
}

function moved(reason: string): StreamEnded {
  return new StreamEnded({ broken: StreamBroken.moved(reason) });
}

/** The frame as a streaming call reads it, or what is wrong with it as {@link StreamEnded}. */
export function streamReadOf(
  frame: InvokeServerFrame,
  stream: Pick<CallStream, 'keepaliveEveryMs'>,
): StreamRead {
  const { frame: body } = frame;
  switch (body.case) {
    case 'accepted': {
      const call = acceptedOf(body.value);
      stream.keepaliveEveryMs(call.keepaliveMs);
      return {
        kind: 'accepted',
        call: {
          ...call,
          upCredits: body.value.upCredits,
          upCreditBytes: Number(body.value.upCreditBytes),
        },
      };
    }
    case 'item':
      return { kind: 'item', payload: body.value.payload };
    case 'credits':
      return { kind: 'credits', items: body.value.items, bytes: Number(body.value.bytes) };
    case 'final':
      return { kind: 'completed', completion: completionOfFinal(body.value) };
    case 'moved':
      throw moved(body.value.reason);
    case 'progress':
      throw violation('progress');
    case 'branch':
      throw violation('a branch result');
    case 'keepalive':
      throw violation('a keepalive');
    case undefined:
      throw new StreamEnded({ violation: ProtocolViolation.emptyFrame() });
  }
}

/** The frame as a broadcast reads it, or what is wrong with it as {@link StreamEnded}. */
export function broadcastReadOf(
  frame: InvokeServerFrame,
  stream: Pick<CallStream, 'keepaliveEveryMs'>,
): BroadcastRead {
  const { frame: body } = frame;
  switch (body.case) {
    case 'accepted': {
      const call = acceptedOf(body.value);
      stream.keepaliveEveryMs(call.keepaliveMs);
      return { kind: 'accepted', call };
    }
    case 'progress':
      return { kind: 'progress', report: progressOf(body.value) };
    case 'branch':
      return { kind: 'branch', frame: body.value };
    case 'final':
      return {
        kind: 'decided',
        completion: completionOfFinal(create(FinalSchema, { ...body.value, branches: [] })),
        branches: body.value.branches,
      };
    case 'moved':
      throw moved(body.value.reason);
    case 'item':
      throw violation('an item');
    case 'credits':
      throw violation('credits');
    case 'keepalive':
      throw violation('a keepalive');
    case undefined:
      throw new StreamEnded({ violation: ProtocolViolation.emptyFrame() });
  }
}

async function reading<T>(stream: CallStream, read: (frame: InvokeServerFrame) => T): Promise<T> {
  const frame = await stream.next();
  try {
    return read(frame);
  } catch (error) {
    if (error instanceof ProtocolViolation) {
      throw new StreamEnded({ violation: error });
    }
    throw error;
  }
}

/** The next frame a streaming caller acts on; a stream that carries no more, or breaks the protocol, throws {@link StreamEnded}. */
export function readStreamFrame(stream: CallStream): Promise<StreamRead> {
  return reading(stream, (frame) => streamReadOf(frame, stream));
}

/** The next frame a broadcast's caller acts on. */
export function readBroadcastFrame(stream: CallStream): Promise<BroadcastRead> {
  return reading(stream, (frame) => broadcastReadOf(frame, stream));
}
