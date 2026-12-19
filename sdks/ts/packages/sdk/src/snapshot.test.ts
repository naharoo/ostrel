import { create } from '@bufbuild/protobuf';
import { timestampFromMs } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';

import { ProtocolViolation } from './outcome.js';
import { snapshotOf } from './snapshot.js';
import {
  CallState as WireState,
  CallStatusSchema,
  Executed as WireExecuted,
  OutcomeCode as WireCode,
  OutcomeSchema,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

const CALL = 'c_01890a5d-ac96-774b-bcce-b302099a8057';
const OP = 'acme.orders.v1.Orders/Create';

function status(
  change: Parameters<typeof create<typeof CallStatusSchema>>[1] = {},
): ReturnType<typeof create<typeof CallStatusSchema>> {
  return create(CallStatusSchema, { callId: CALL, op: OP, state: WireState.RUNNING, ...change });
}

describe('the snapshot of a call status', () => {
  it('says where the call stands', () => {
    expect(
      snapshotOf(status({ cancelRequested: true, deadline: timestampFromMs(1_700_000_000_123) })),
    ).toEqual({
      callId: CALL,
      op: OP,
      state: 'RUNNING',
      cancelRequested: true,
      deadlineMs: 1_700_000_000_123,
      completion: undefined,
    });
  });

  it('has no deadline where the status names none', () => {
    expect(snapshotOf(status()).deadlineMs).toBeUndefined();
  });

  it('carries how a finished call ended', () => {
    const payload = Uint8Array.from([9]);
    const snapshot = snapshotOf(
      status({
        state: WireState.COMPLETED,
        payload,
        outcome: create(OutcomeSchema, { code: WireCode.OK, executed: WireExecuted.YES }),
      }),
    );
    expect(snapshot.completion).toEqual({ kind: 'response', payload, executed: 'yes' });
  });

  it('refuses a state it cannot read', () => {
    expect(() => snapshotOf(status({ state: WireState.CALL_STATE_UNSPECIFIED }))).toThrow(
      ProtocolViolation.statusStateUnreadable(),
    );
  });

  it('refuses a call id that is none', () => {
    expect(() => snapshotOf(status({ callId: 'nope' }))).toThrow(
      ProtocolViolation.statusCallNotACallId('nope'),
    );
  });

  it('refuses an op that is none', () => {
    expect(() => snapshotOf(status({ op: 'nope' }))).toThrow(
      ProtocolViolation.statusOpNotAnOpId('nope'),
    );
  });
});
