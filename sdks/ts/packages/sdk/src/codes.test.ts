import { describe, expect, it } from 'vitest';

import {
  callStateFromWire,
  executedFromWire,
  outcomeCodeFromWire,
  rejectReasonFromWire,
  type CallState,
  type OutcomeCode,
  type RejectReason,
} from './codes.js';

describe('the outcome code of the wire', () => {
  const names: readonly (readonly [number, OutcomeCode])[] = [
    [1, 'OK'],
    [2, 'APP_ERROR'],
    [3, 'REJECTED'],
    [4, 'THROTTLED'],
    [5, 'OVERLOADED'],
    [6, 'NO_RESPONDERS'],
    [7, 'UNAVAILABLE'],
    [8, 'RESPONDER_LOST'],
    [9, 'RESPONDER_FAILED'],
    [10, 'DEADLINE_EXCEEDED'],
    [11, 'CANCELLED'],
    [12, 'STREAM_INTERRUPTED'],
    [13, 'INCOMPLETE'],
    [14, 'IDEMPOTENCY_CONFLICT'],
    [15, 'RESULT_EXPIRED'],
    [16, 'INTERNAL'],
  ];

  it.each(names)('names %i %s', (wire, name) => {
    expect(outcomeCodeFromWire(wire)).toBe(name);
  });

  it.each([0, 17, -1, 2.5])('names nothing for %s', (wire) => {
    expect(outcomeCodeFromWire(wire)).toBeUndefined();
  });
});

describe('the execution of the wire', () => {
  it.each([
    [1, 'no'],
    [2, 'yes'],
    [3, 'unknown'],
    // The node saying nothing is not the node saying it may have run: `unknown` forbids repeating an
    // at-most-once call, and an absence of information is not that claim. A number this sdk does not
    // know is the same absence, which is the face of this a conformant node can show after the enum grows.
    [0, 'unspecified'],
    [9, 'unspecified'],
  ] as const)('reads %i as %s', (wire, executed) => {
    expect(executedFromWire(wire)).toBe(executed);
  });
});

describe('the reject reason of the wire', () => {
  const names: readonly (readonly [number, RejectReason])[] = [
    [1, 'UNAUTHENTICATED'],
    [2, 'PERMISSION_DENIED'],
    [3, 'INVALID_ARGUMENT'],
    [4, 'NOT_FOUND'],
    [5, 'PAYLOAD_TOO_LARGE'],
    [6, 'UNSUPPORTED'],
    [7, 'POLICY_INVALID'],
    [8, 'INCOMPATIBLE_CONTRACT'],
    [9, 'SDK_UNSUPPORTED'],
  ];

  it.each(names)('names %i %s', (wire, name) => {
    expect(rejectReasonFromWire(wire)).toBe(name);
  });

  it.each([0, 10, -3])('names nothing for %s, which no rejection carries', (wire) => {
    expect(rejectReasonFromWire(wire)).toBeUndefined();
  });
});

describe('the state of a call of the wire', () => {
  const names: readonly (readonly [number, CallState])[] = [
    [1, 'ADMITTED'],
    [2, 'WAITING'],
    [3, 'QUEUED'],
    [4, 'RUNNING'],
    [5, 'BACKOFF'],
    [6, 'COMPLETED'],
  ];

  it.each(names)('names %i %s', (wire, name) => {
    expect(callStateFromWire(wire)).toBe(name);
  });

  it.each([0, 7])('names nothing for %s', (wire) => {
    expect(callStateFromWire(wire)).toBeUndefined();
  });
});
