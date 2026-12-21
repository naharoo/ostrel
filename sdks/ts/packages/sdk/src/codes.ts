import {
  CallState as WireCallState,
  Executed as WireExecuted,
  OutcomeCode as WireOutcomeCode,
  RejectReason as WireRejectReason,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

export type OutcomeCode =
  | 'OK'
  | 'APP_ERROR'
  | 'REJECTED'
  | 'THROTTLED'
  | 'OVERLOADED'
  | 'NO_RESPONDERS'
  | 'UNAVAILABLE'
  | 'RESPONDER_LOST'
  | 'RESPONDER_FAILED'
  | 'DEADLINE_EXCEEDED'
  | 'CANCELLED'
  | 'STREAM_INTERRUPTED'
  | 'INCOMPLETE'
  | 'IDEMPOTENCY_CONFLICT'
  | 'RESULT_EXPIRED'
  | 'INTERNAL';

/**
 * Whether the op's handler ran.
 *
 * `unspecified` is the node having said nothing readable, which is **not** `unknown`: `unknown` is the node
 * saying the handler may have run, and that is what forbids repeating an at-most-once call.
 */
export type Executed = 'yes' | 'no' | 'unknown' | 'unspecified';

export type RejectReason =
  | 'UNAUTHENTICATED'
  | 'PERMISSION_DENIED'
  | 'INVALID_ARGUMENT'
  | 'NOT_FOUND'
  | 'PAYLOAD_TOO_LARGE'
  | 'UNSUPPORTED'
  | 'POLICY_INVALID'
  | 'INCOMPATIBLE_CONTRACT'
  | 'SDK_UNSUPPORTED';

export type CallState = 'ADMITTED' | 'WAITING' | 'QUEUED' | 'RUNNING' | 'BACKOFF' | 'COMPLETED';

/** A generated enum value as the number it is, which is what the wire carries. */
function plain(value: number): number {
  return value;
}

/** The outcome a number names; nothing for a number that names none, the unspecified one included. */
export function outcomeCodeFromWire(value: number): OutcomeCode | undefined {
  if (value === plain(WireOutcomeCode.OUTCOME_CODE_UNSPECIFIED)) {
    return undefined;
  }
  return WireOutcomeCode[value] as OutcomeCode | undefined;
}

/** `unspecified` for a number that names no value, the unspecified one included. */
export function executedFromWire(value: number): Executed {
  switch (value) {
    case plain(WireExecuted.NO):
      return 'no';
    case plain(WireExecuted.YES):
      return 'yes';
    case plain(WireExecuted.UNKNOWN):
      return 'unknown';
    default:
      return 'unspecified';
  }
}

/** The reason a rejection names; nothing for the unspecified one and for a reason this sdk does not know. */
export function rejectReasonFromWire(value: number): RejectReason | undefined {
  if (value === plain(WireRejectReason.REJECT_REASON_UNSPECIFIED)) {
    return undefined;
  }
  return WireRejectReason[value] as RejectReason | undefined;
}

export function callStateFromWire(value: number): CallState | undefined {
  if (value === plain(WireCallState.CALL_STATE_UNSPECIFIED)) {
    return undefined;
  }
  return WireCallState[value] as CallState | undefined;
}
