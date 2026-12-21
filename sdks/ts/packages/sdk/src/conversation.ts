import type { Timestamp } from '@bufbuild/protobuf/wkt';
import { timestampMs } from '@bufbuild/protobuf/wkt';

import { ProtocolViolation, StreamBroken, completionOfFinal, type Completion } from './outcome.js';
import type { FrameKind } from './outcome.js';
import { isCallId } from './ids.js';
import { StreamEnded, type CallStream } from './wire/call-stream.js';
import type {
  Accepted,
  InvokeServerFrame,
  Progress,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { DEFAULT_KEEPALIVE_MS } from './wire/call-stream.js';

const SHORTEST_KEEPALIVE_MS = 1_000;
const LONGEST_KEEPALIVE_MS = 3_600_000;
const LATEST_DATE_MS = 8_640_000_000_000_000;

/** The call Ostrel accepted, as a caller acts on it. */
export interface AcceptedCall {
  readonly callId: string;
  /** When the call ends whatever happens, as wall-clock milliseconds, which bounds every re-attach of it. */
  readonly deadlineMs: number;
  /** Whether the call joined one an earlier caller had already made. */
  readonly attached: boolean;
  readonly deprecated: boolean;
  /** How often the node serving the call sends a keepalive, kept between the shortest and the longest interval believed. */
  readonly keepaliveMs: number;
}

/** What a call's responder reported about how far it is. */
export interface ProgressReport {
  readonly percent: number | undefined;
  readonly message: string;
  /** When the node recorded the report, as wall-clock milliseconds, if it said. */
  readonly atMs: number | undefined;
}

/** What one frame of a call stream told a request-response caller. */
export type Read =
  | { readonly kind: 'accepted'; readonly call: AcceptedCall }
  | { readonly kind: 'progress'; readonly report: ProgressReport }
  | { readonly kind: 'branch' }
  | { readonly kind: 'completed'; readonly completion: Completion };

function wallMs(at: Timestamp): number | undefined {
  const ms = timestampMs(at);
  return Math.abs(ms) > LATEST_DATE_MS ? undefined : ms;
}

function keepaliveMsOf(frame: Accepted): number {
  const named = frame.keepaliveInterval;
  const ms = named === undefined ? 0 : Number(named.seconds) * 1000 + named.nanos / 1_000_000;
  return ms > 0
    ? Math.min(Math.max(ms, SHORTEST_KEEPALIVE_MS), LONGEST_KEEPALIVE_MS)
    : DEFAULT_KEEPALIVE_MS;
}

/** The call an accepted frame names, or the {@link ProtocolViolation} of a frame that does not hold together. */
export function acceptedOf(frame: Accepted): AcceptedCall {
  if (!isCallId(frame.callId)) {
    throw ProtocolViolation.acceptedNotACallId(frame.callId);
  }
  if (frame.deadline === undefined) {
    throw ProtocolViolation.acceptedWithoutDeadline();
  }
  const deadlineMs = wallMs(frame.deadline);
  if (deadlineMs === undefined) {
    throw ProtocolViolation.acceptedDeadlineNotATime();
  }
  return {
    callId: frame.callId,
    deadlineMs,
    attached: frame.attached,
    deprecated: frame.deprecated,
    keepaliveMs: keepaliveMsOf(frame),
  };
}

const MAX_PERCENT = 100;

/** The report a progress frame carries, or the {@link ProtocolViolation} of a percent above a hundred. */
export function progressOf(frame: Progress): ProgressReport {
  if (frame.percent !== undefined && frame.percent > MAX_PERCENT) {
    throw ProtocolViolation.progressOutOfRange(frame.percent);
  }
  return {
    percent: frame.percent,
    message: frame.message,
    atMs: frame.at === undefined ? undefined : wallMs(frame.at),
  };
}

const NEVER_SENT: Readonly<Record<'item' | 'credits' | 'keepalive', FrameKind>> = {
  item: 'an item',
  credits: 'credits',
  keepalive: 'a keepalive',
};

/** What a frame of a call stream tells the caller; an accepted call sets how long the stream waits for a keepalive. */
export function readOf(
  frame: InvokeServerFrame,
  stream: Pick<CallStream, 'keepaliveEveryMs'>,
): Read {
  const { frame: body } = frame;
  switch (body.case) {
    case 'accepted': {
      const call = acceptedOf(body.value);
      stream.keepaliveEveryMs(call.keepaliveMs);
      return { kind: 'accepted', call };
    }
    case 'progress':
      return { kind: 'progress', report: progressOf(body.value) };
    case 'final':
      return { kind: 'completed', completion: completionOfFinal(body.value) };
    case 'branch':
      return { kind: 'branch' };
    case 'moved':
      throw new StreamEnded({ broken: StreamBroken.moved(body.value.reason) });
    case 'item':
    case 'credits':
    case 'keepalive':
      throw new StreamEnded({
        violation: ProtocolViolation.unexpectedFrame(NEVER_SENT[body.case]),
      });
    case undefined:
      throw new StreamEnded({ violation: ProtocolViolation.emptyFrame() });
  }
}

/**
 * The next frame a request-response caller acts on. A stream that carries no more, or a frame that breaks the call
 * protocol, throws {@link StreamEnded} with the reason.
 */
export async function readFrame(stream: CallStream): Promise<Read> {
  const frame = await stream.next();
  try {
    return readOf(frame, stream);
  } catch (error) {
    if (error instanceof ProtocolViolation) {
      throw new StreamEnded({ violation: error });
    }
    throw error;
  }
}
