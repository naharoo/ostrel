import { create } from '@bufbuild/protobuf';

import {
  AppErrorSchema,
  CancelAckSchema,
  FailureSchema,
  ResultSchema,
  type Result,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { wireAttempt } from './frames.js';
import type { AttemptRef } from './attempt-ref.js';
import type { Handled } from './serving.js';

const UNDECLARED_ERROR = 'UNDECLARED_ERROR';
const DRAIN_TIMEOUT = 'DRAIN_TIMEOUT';

/** Why an attempt ended `RESPONDER_FAILED`. */
export type Failed =
  | 'panicked'
  | 'undeclared'
  | 'drain_timeout'
  | 'no_handler'
  | 'unreadable_invocation'
  | 'unknown_registration'
  | 'wrong_pattern';

/**
 * How an attempt ended, ready to be reported. The details a responder sends are fixed text of this runtime, never
 * what a handler said: a stack trace or a database error must not reach a caller, so what went wrong is logged
 * where the responder runs and the node is told only which kind of failure it was.
 */
export type Reported =
  | { readonly kind: 'response'; readonly payload: Uint8Array }
  | {
      readonly kind: 'declared';
      readonly typeName: string;
      readonly payload: Uint8Array;
      readonly retryable: boolean;
      readonly message: string;
    }
  | { readonly kind: 'cancelled' }
  | { readonly kind: 'failed'; readonly failed: Failed };

export function failedDetail(failed: Failed): string {
  switch (failed) {
    case 'panicked':
      return 'the handler panicked';
    case 'undeclared':
      return 'the handler failed with an error the op does not declare';
    case 'drain_timeout':
      return 'the responder stopped before the handler finished';
    case 'no_handler':
      return 'the responder serves no handler for the op';
    case 'unreadable_invocation':
      return 'the responder cannot read the invocation';
    case 'unknown_registration':
      return 'the responder holds no registration of the invocation';
    case 'wrong_pattern':
      return 'the handler of the op serves another exchange pattern than the invocation';
  }
}

export function failedDetailCode(failed: Failed): string {
  switch (failed) {
    case 'undeclared':
      return UNDECLARED_ERROR;
    case 'drain_timeout':
      return DRAIN_TIMEOUT;
    case 'panicked':
    case 'no_handler':
    case 'unreadable_invocation':
    case 'unknown_registration':
    case 'wrong_pattern':
      return '';
  }
}

export function reportedOf(handled: Handled): Reported {
  switch (handled.kind) {
    case 'response':
    case 'declared':
    case 'cancelled':
      return handled;
    case 'undeclared':
      return { kind: 'failed', failed: 'undeclared' };
  }
}

/** The `Result` frame that reports how the attempt ended. */
export function resultOf(attempt: AttemptRef, reported: Reported): Result {
  const ref = wireAttempt(attempt);
  switch (reported.kind) {
    case 'response':
      return create(ResultSchema, { ref, result: { case: 'payload', value: reported.payload } });
    case 'declared':
      return create(ResultSchema, {
        ref,
        result: {
          case: 'appError',
          value: create(AppErrorSchema, {
            type: reported.typeName,
            payload: reported.payload,
            retryable: reported.retryable,
            message: reported.message,
          }),
        },
      });
    case 'cancelled':
      return create(ResultSchema, {
        ref,
        result: { case: 'cancelled', value: create(CancelAckSchema) },
      });
    case 'failed':
      return create(ResultSchema, {
        ref,
        result: {
          case: 'failure',
          value: create(FailureSchema, {
            detail: failedDetail(reported.failed),
            detailCode: failedDetailCode(reported.failed),
          }),
        },
      });
  }
}
