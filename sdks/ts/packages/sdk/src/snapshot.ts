import { create } from '@bufbuild/protobuf';
import { timestampMs } from '@bufbuild/protobuf/wkt';

import { callStateFromWire, type CallState } from './codes.js';
import { isCallId, isOpId } from './ids.js';
import { ProtocolViolation, completionOfFinal, type Completion } from './outcome.js';
import { FinalSchema, type CallStatus } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

/** Where a call stands, as a status read and a cancel report it. */
export interface CallSnapshot {
  readonly callId: string;
  readonly op: string;
  readonly state: CallState;
  readonly cancelRequested: boolean;
  readonly deadlineMs: number | undefined;
  /** How the call ended, once it did and the status carries it. */
  readonly completion: Completion | undefined;
}

/** The snapshot a status says; a status that does not hold together is a {@link ProtocolViolation}. */
export function snapshotOf(status: CallStatus): CallSnapshot {
  const state = callStateFromWire(status.state);
  if (state === undefined) {
    throw ProtocolViolation.statusStateUnreadable();
  }
  if (!isCallId(status.callId)) {
    throw ProtocolViolation.statusCallNotACallId(status.callId);
  }
  if (!isOpId(status.op)) {
    throw ProtocolViolation.statusOpNotAnOpId(status.op);
  }
  return {
    callId: status.callId,
    op: status.op,
    state,
    cancelRequested: status.cancelRequested,
    deadlineMs: status.deadline === undefined ? undefined : timestampMs(status.deadline),
    completion:
      status.outcome === undefined
        ? undefined
        : completionOfFinal(
            create(FinalSchema, {
              outcome: status.outcome,
              payload: status.payload,
              branches: status.branches,
            }),
          ),
  };
}
