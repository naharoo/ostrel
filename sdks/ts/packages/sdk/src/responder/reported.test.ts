import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import {
  AppErrorSchema,
  CancelAckSchema,
  FailureSchema,
  ResultSchema,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import {
  failedDetail,
  failedDetailCode,
  reportedOf,
  resultOf,
  type Failed,
  type Reported,
} from './reported.js';

const ATTEMPT = { callId: 'c_01890a5d-ac96-774b-bcce-b302099a8057', branch: '', attempt: 3 };
const REF = { callId: ATTEMPT.callId, branch: '', attempt: 3 };

describe('how a handler ended, as the node is told', () => {
  it('is the response it answered', () => {
    const result = resultOf(ATTEMPT, { kind: 'response', payload: Uint8Array.from([1, 2]) });
    expect(result).toEqual(
      create(ResultSchema, {
        ref: REF,
        result: { case: 'payload', value: Uint8Array.from([1, 2]) },
      }),
    );
  });

  it('is the declared error it answered, with what it vouched and said', () => {
    const result = resultOf(ATTEMPT, {
      kind: 'declared',
      typeName: 'acme.v1.Gone',
      payload: Uint8Array.from([7]),
      retryable: true,
      message: 'none left',
    });
    expect(result.result).toEqual({
      case: 'appError',
      value: create(AppErrorSchema, {
        type: 'acme.v1.Gone',
        payload: Uint8Array.from([7]),
        retryable: true,
        message: 'none left',
      }),
    });
  });

  it('is an acknowledgement of the cancel when the handler stopped for it', () => {
    expect(resultOf(ATTEMPT, { kind: 'cancelled' }).result).toEqual({
      case: 'cancelled',
      value: create(CancelAckSchema),
    });
  });

  it.each([
    ['panicked', 'the handler panicked', ''],
    ['undeclared', 'the handler failed with an error the op does not declare', 'UNDECLARED_ERROR'],
    ['drain_timeout', 'the responder stopped before the handler finished', 'DRAIN_TIMEOUT'],
    ['no_handler', 'the responder serves no handler for the op', ''],
    ['unreadable_invocation', 'the responder cannot read the invocation', ''],
    ['unknown_registration', 'the responder holds no registration of the invocation', ''],
    [
      'wrong_pattern',
      'the handler of the op serves another exchange pattern than the invocation',
      '',
    ],
  ] satisfies [Failed, string, string][])(
    'is a failure of fixed text for %s, never what the handler said',
    (failed, detail, detailCode) => {
      expect(failedDetail(failed)).toBe(detail);
      expect(failedDetailCode(failed)).toBe(detailCode);
      expect(resultOf(ATTEMPT, { kind: 'failed', failed }).result).toEqual({
        case: 'failure',
        value: create(FailureSchema, { detail, detailCode }),
      });
    },
  );

  it('is read from how the handler was handled, an undeclared error being a failure with no text of its own', () => {
    const response: Reported = { kind: 'response', payload: Uint8Array.from([1]) };
    expect(reportedOf(response)).toEqual(response);
    expect(reportedOf({ kind: 'cancelled' })).toEqual({ kind: 'cancelled' });
    expect(
      reportedOf({
        kind: 'declared',
        typeName: 'T',
        payload: new Uint8Array(),
        retryable: false,
        message: '',
      }),
    ).toEqual({
      kind: 'declared',
      typeName: 'T',
      payload: new Uint8Array(),
      retryable: false,
      message: '',
    });
    expect(reportedOf({ kind: 'undeclared', description: 'db password is hunter2' })).toEqual({
      kind: 'failed',
      failed: 'undeclared',
    });
  });
});
