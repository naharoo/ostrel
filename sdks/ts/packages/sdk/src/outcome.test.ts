import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import {
  AppErrorSchema,
  Executed as WireExecuted,
  FinalSchema,
  OutcomeCode as WireCode,
  OutcomeSchema,
  RejectReason as WireReason,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import {
  OstrelCallError,
  Failure,
  Interruption,
  ProtocolViolation,
  StreamBroken,
  completionOfFinal,
  failureOfCompletion,
  type Completion,
} from './outcome.js';

const payload = Uint8Array.from([1, 2, 3]);

function final(
  outcome: Parameters<typeof create<typeof OutcomeSchema>>[1],
): ReturnType<typeof create<typeof FinalSchema>> {
  return create(FinalSchema, { outcome: create(OutcomeSchema, outcome), payload });
}

function failed(completion: Completion): Failure {
  if (completion.kind !== 'failed') {
    throw new Error(`expected a failure, got ${completion.kind}`);
  }
  return completion.failure;
}

describe('the completion a final frame carries', () => {
  it('is the response for OK, with the execution the outcome says', () => {
    expect(completionOfFinal(final({ code: WireCode.OK, executed: WireExecuted.YES }))).toEqual({
      kind: 'response',
      payload,
      executed: 'yes',
    });
  });

  it('is the declared error for APP_ERROR', () => {
    const app = create(AppErrorSchema, {
      type: 'acme.Nope',
      payload,
      retryable: true,
      message: 'no',
    });
    expect(
      completionOfFinal(
        final({ code: WireCode.APP_ERROR, executed: WireExecuted.NO, appError: app }),
      ),
    ).toEqual({
      kind: 'declared',
      error: { typeName: 'acme.Nope', payload, retryable: true, message: 'no', executed: 'no' },
    });
  });

  it('is a protocol violation for APP_ERROR without an error', () => {
    const failure = failed(completionOfFinal(final({ code: WireCode.APP_ERROR })));
    expect(failure.code).toBe('INTERNAL');
    expect(failure.interruption?.cause).toEqual(ProtocolViolation.appErrorWithoutError());
  });

  it('is a protocol violation for a final frame without an outcome', () => {
    const failure = failed(completionOfFinal(create(FinalSchema, {})));
    expect(failure.interruption?.cause).toEqual(ProtocolViolation.finalWithoutOutcome());
  });

  it('is a protocol violation for an outcome code no sdk can read', () => {
    const failure = failed(completionOfFinal(final({ code: 99 as unknown as WireCode })));
    expect(failure.interruption?.cause).toEqual(ProtocolViolation.outcomeUnreadable());
    expect(
      failed(completionOfFinal(final({ code: WireCode.OUTCOME_CODE_UNSPECIFIED }))).detail,
    ).toBe(
      'the gateway broke the call protocol: its final frame reports an outcome this sdk cannot read',
    );
  });

  it('carries everything the outcome says for every other code', () => {
    const failure = failed(
      completionOfFinal(
        final({
          code: WireCode.THROTTLED,
          executed: WireExecuted.NO,
          rejectReason: WireReason.REJECT_REASON_UNSPECIFIED,
          detail: 'slow down',
          detailCode: 'QUOTA',
          attempts: 2,
          retryAfter: { seconds: 3n, nanos: 500_000_000 },
          quotaLimit: { quota: 'q', limit: 10, window: { seconds: 60n, nanos: 0 } },
        }),
      ),
    );
    expect(failure).toMatchObject({
      code: 'THROTTLED',
      executed: 'no',
      rejectReason: undefined,
      detail: 'slow down',
      detailCode: 'QUOTA',
      attempts: 2,
      retryAfterMs: 3_500,
      interruption: undefined,
      quotaLimit: { quota: 'q', limit: 10, windowMs: 60_000 },
    });
  });

  it('carries the reject reason of a rejection', () => {
    const failure = failed(
      completionOfFinal(
        final({
          code: WireCode.REJECTED,
          executed: WireExecuted.NO,
          rejectReason: WireReason.PAYLOAD_TOO_LARGE,
        }),
      ),
    );
    expect(failure.rejectReason).toBe('PAYLOAD_TOO_LARGE');
  });

  it.each([
    [WireCode.UNAVAILABLE, 'UNAVAILABLE'],
    [WireCode.NO_RESPONDERS, 'NO_RESPONDERS'],
    [WireCode.CANCELLED, 'CANCELLED'],
    [WireCode.RESULT_EXPIRED, 'RESULT_EXPIRED'],
    [WireCode.INTERNAL, 'INTERNAL'],
  ] as const)('is a failure with the code %i', (wire, code) => {
    expect(failed(completionOfFinal(final({ code: wire }))).code).toBe(code);
  });

  it('has no retry-after, no quota limit and no window where the wire has none', () => {
    const failure = failed(
      completionOfFinal(final({ code: WireCode.OVERLOADED, quotaLimit: { quota: 'q', limit: 1 } })),
    );
    expect(failure.retryAfterMs).toBeUndefined();
    expect(failure.quotaLimit).toEqual({ quota: 'q', limit: 1, windowMs: undefined });
  });
});

describe('the failure of an interruption', () => {
  const rpc = StreamBroken.rpc('UNAVAILABLE', 'draining');

  it.each([
    [Interruption.beforeAccepted(rpc), 'UNAVAILABLE', 'unknown', undefined, undefined],
    [Interruption.reattach(rpc), 'UNAVAILABLE', 'unknown', undefined, undefined],
    [
      Interruption.beforeAccepted(StreamBroken.neverWritten('refused')),
      'UNAVAILABLE',
      'no',
      undefined,
      undefined,
    ],
    [Interruption.streamLost(rpc), 'STREAM_INTERRUPTED', 'unknown', undefined, undefined],
    [Interruption.deadlinePassed(), 'DEADLINE_EXCEEDED', 'unknown', undefined, undefined],
    [
      Interruption.protocol(ProtocolViolation.emptyFrame()),
      'INTERNAL',
      'unknown',
      undefined,
      undefined,
    ],
    [Interruption.invalidRequest('bad'), 'REJECTED', 'no', 'INVALID_ARGUMENT', undefined],
    [Interruption.unreadableResponse('x', 'yes'), 'INTERNAL', 'yes', undefined, 'INVALID_RESPONSE'],
    [
      Interruption.undeclaredError('p.E', 'no'),
      'RESPONDER_FAILED',
      'no',
      undefined,
      'UNDECLARED_ERROR',
    ],
  ] as const)('says %#', (interruption, code, executed, rejectReason, detailCode) => {
    const failure = Failure.interrupted(interruption);
    expect(failure).toMatchObject({
      code,
      executed,
      rejectReason,
      attempts: 0,
      retryAfterMs: undefined,
      interruption,
    });
    expect(failure.detailCode).toBe(detailCode ?? '');
  });

  it('says the caller has no token as a rejection that never ran', () => {
    const failure = Failure.interrupted(Interruption.unauthenticated('no assertion'));
    expect(failure).toMatchObject({
      code: 'REJECTED',
      executed: 'no',
      rejectReason: 'UNAUTHENTICATED',
    });
  });

  it('keeps the error that left the caller without a token as the cause', () => {
    const cause = new Error('the endpoint refused');
    expect(Failure.interrupted(Interruption.unauthenticated(cause)).interruption?.cause).toBe(
      cause,
    );
  });

  it('says a failed attach for want of a token as an unknown execution', () => {
    const failure = Failure.interrupted(Interruption.attachUnauthenticated('no assertion'));
    expect(failure).toMatchObject({
      code: 'UNAVAILABLE',
      executed: 'unknown',
      rejectReason: undefined,
    });
  });

  it('stays unknown, with the same break, where an earlier submission may have been written', () => {
    const never = Failure.interrupted(
      Interruption.beforeAccepted(StreamBroken.neverWritten('refused')),
    );
    expect(never.withoutProofOfNothingWritten()).toMatchObject({
      code: 'UNAVAILABLE',
      executed: 'unknown',
      detail: expect.stringContaining('UNAVAILABLE: refused') as string,
    });
    const other = Failure.interrupted(Interruption.beforeAccepted(rpc));
    expect(other.withoutProofOfNothingWritten()).toBe(other);
  });

  it('flattens the chain of causes into its detail', () => {
    const failure = Failure.interrupted(Interruption.beforeAccepted(rpc));
    expect(failure.detail).toBe(
      "the call's stream broke before Ostrel accepted the call, which may have admitted it already: the gateway ended the call's stream UNAVAILABLE: draining",
    );
  });
});

describe('the messages of what broke a stream', () => {
  it.each([
    [StreamBroken.noNodeAnswered(), 'no node answered within the time an attempt is given'],
    [StreamBroken.neverWritten('refused'), 'no sending of the call reached a node: refused'],
    [StreamBroken.closed(), "the gateway closed the call's stream without a final frame"],
    [
      StreamBroken.silent(90_000),
      "the call's stream carried no frame for 90s, so the gateway serving it is gone",
    ],
    [StreamBroken.moved('draining'), 'the node serving the call moved it elsewhere: draining'],
    [StreamBroken.rpc('NOT_FOUND', 'x'), "the gateway ended the call's stream NOT_FOUND: x"],
  ])('says %#', (broken, message) => {
    expect(broken.message).toBe(message);
  });
});

describe('the messages of a protocol violation', () => {
  it.each([
    [ProtocolViolation.emptyFrame(), "a server frame of the call's stream carries no frame"],
    [
      ProtocolViolation.unexpectedFrame('a branch result'),
      "the call's stream carried a branch result, which a call of its kind is never sent",
    ],
    [
      ProtocolViolation.beforeAccepted('progress'),
      "the call's stream carried progress before Ostrel accepted the call",
    ],
    [
      ProtocolViolation.progressOutOfRange(101),
      'the call reports progress of 101 percent, which is more than a hundred',
    ],
    [ProtocolViolation.acceptedTwice(), 'the gateway accepted the call twice'],
    [
      ProtocolViolation.acceptedAfterBranch(),
      'the gateway accepted the call after it sent a branch of it',
    ],
    [
      ProtocolViolation.attachedAnotherCall('c_x'),
      'the gateway attached the caller to `c_x`, which is another call',
    ],
    [
      ProtocolViolation.completedBeforeAccepted(),
      "the call's stream completed the call before Ostrel accepted it",
    ],
    [
      ProtocolViolation.acceptedNotACallId('zz'),
      'the call `zz` the gateway accepted is no call id',
    ],
    [
      ProtocolViolation.acceptedWithoutDeadline(),
      'the call the gateway accepted carries no deadline',
    ],
    [
      ProtocolViolation.acceptedDeadlineNotATime(),
      'the deadline of the call the gateway accepted is no point in time',
    ],
    [
      ProtocolViolation.statusCallNotACallId('zz'),
      'the gateway reports the status of a call whose id `zz` is no call id',
    ],
    [
      ProtocolViolation.statusOpNotAnOpId('zz'),
      'the call `zz` the gateway reports the status of is of no op id',
    ],
    [
      ProtocolViolation.statusDeadlineNotATime(),
      'the deadline of the call the gateway reports the status of is no point in time',
    ],
    [
      ProtocolViolation.statusStateUnreadable(),
      'the gateway reports a call in a state this sdk cannot read',
    ],
  ])('says %#', (violation, message) => {
    expect(violation.message).toBe(message);
  });
});

describe('the error a thrown failure is', () => {
  it('says the code and the execution, and the detail the gateway gave', () => {
    const failure = failed(
      completionOfFinal(
        final({ code: WireCode.RESPONDER_FAILED, executed: WireExecuted.UNKNOWN, detail: 'boom' }),
      ),
    );
    expect(new OstrelCallError(failureOfCompletion(failure)).message).toBe(
      'the call ended RESPONDER_FAILED, executed UNKNOWN: boom',
    );
  });

  it('says the detail of a failure the sdk stood in for as well', () => {
    const failure = Failure.interrupted(Interruption.deadlinePassed());
    expect(new OstrelCallError(failureOfCompletion(failure)).message).toBe(
      "the call ended DEADLINE_EXCEEDED, executed UNKNOWN: the call's deadline passed while the sdk was re-attaching to it",
    );
  });

  it('says a declared error as the op reporting it', () => {
    const error = new OstrelCallError({
      kind: 'declared',
      error: { type: 'X' },
      message: 'm',
      retryable: false,
      executed: 'no',
    });
    expect(error.message).toBe('the op reported an error it declares: m');
    expect(error.failure.kind).toBe('declared');
  });

  it('says a declared error with an empty message as one without', () => {
    const error = new OstrelCallError({
      kind: 'declared',
      error: {},
      message: '',
      retryable: false,
      executed: 'no',
    });
    expect(error.message).toBe('the op reported an error it declares');
  });

  it('says a declared error without a message by its executed state', () => {
    const error = new OstrelCallError({
      kind: 'declared',
      error: { type: 'X' },
      message: undefined,
      retryable: false,
      executed: 'yes',
    });
    expect(error.message).toBe('the op reported an error it declares');
  });
});

describe('the public failure of a failure', () => {
  it('has the code, the reason and the rest as the wire carried them, empty text as nothing', () => {
    const failure = failed(
      completionOfFinal(
        final({
          code: WireCode.REJECTED,
          executed: WireExecuted.NO,
          rejectReason: WireReason.INVALID_ARGUMENT,
        }),
      ),
    );
    expect(failureOfCompletion(failure)).toEqual({
      kind: 'ostrel',
      code: 'REJECTED',
      executed: 'no',
      rejectReason: 'INVALID_ARGUMENT',
      detail: undefined,
      detailCode: undefined,
      attempts: 0,
      retryAfterMs: undefined,
      quotaLimit: undefined,
    });
  });
});

describe('the interruption a public failure names', () => {
  it('is nothing for a call a final frame of the gateway decided', () => {
    const failure = failed(
      completionOfFinal(final({ code: WireCode.REJECTED, executed: WireExecuted.NO })),
    );
    expect(failureOfCompletion(failure).interruption).toBeUndefined();
  });

  it.each([
    [
      'a break of the stream before the call was accepted',
      Interruption.beforeAccepted(StreamBroken.closed()),
      { kind: 'before_accepted', cause: { kind: 'closed', code: undefined } },
    ],
    [
      'a break the gateway ended with a code',
      Interruption.beforeAccepted(StreamBroken.rpc('UNAVAILABLE', 'gone')),
      { kind: 'before_accepted', cause: { kind: 'rpc', code: 'UNAVAILABLE' } },
    ],
    [
      'a re-attach that could not be made',
      Interruption.reattach(StreamBroken.silent(15_000)),
      { kind: 'reattach', cause: { kind: 'silent', code: undefined } },
    ],
    [
      'a deadline that passed while re-attaching, which has no cause',
      Interruption.deadlinePassed(),
      { kind: 'deadline_passed', cause: undefined },
    ],
    [
      'a violation of the call protocol',
      Interruption.protocol(ProtocolViolation.branchRepeated('east')),
      { kind: 'protocol', cause: { kind: 'branch_repeated', code: undefined } },
    ],
    [
      'a stream that broke after the call was accepted',
      Interruption.streamLost(StreamBroken.closed()),
      { kind: 'stream_lost', cause: { kind: 'closed', code: undefined } },
    ],
    [
      'a caller with no token, whose cause is no break and no violation',
      Interruption.unauthenticated('no token'),
      { kind: 'unauthenticated', cause: undefined },
    ],
  ])('is %s', (_what, interruption, expected) => {
    expect(failureOfCompletion(Failure.interrupted(interruption)).interruption).toEqual(expected);
  });
});
