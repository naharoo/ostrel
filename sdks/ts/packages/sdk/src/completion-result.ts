import { fromBinary, type Message } from '@bufbuild/protobuf';

import { Failure, Interruption, failureOfCompletion, type Completion } from './outcome.js';
import type { OpSpec } from './ops.js';
import type { CallFailure, Result } from './result.js';

export function failed<E>(failure: Failure): Result<never, E> {
  return { ok: false, failure: failureOfCompletion(failure) };
}

function unreadable<E>(reason: unknown, completion: Completion): Result<never, E> {
  const executed =
    completion.kind === 'failed'
      ? 'unknown'
      : completion.kind === 'declared'
        ? completion.error.executed
        : completion.executed;
  return failed(Failure.interrupted(Interruption.unreadableResponse(String(reason), executed)));
}

/** How a call ended without a response, as the op's own types: the error it declares, or the failure of the call. */
export function failedResultOf<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  completion: Exclude<Completion, { readonly kind: 'response' }>,
): Result<never, E> {
  if (completion.kind === 'failed') {
    return { ok: false, failure: failureOfCompletion(completion.failure) };
  }
  const { error } = completion;
  let decoded: E | undefined;
  try {
    decoded = spec.errors.decode(error.typeName, error.payload);
  } catch (cause) {
    return unreadable(cause instanceof Error ? cause.message : cause, completion);
  }
  if (decoded === undefined) {
    return failed(
      Failure.interrupted(Interruption.undeclaredError(error.typeName, error.executed)),
    );
  }
  const failure: CallFailure<E> = {
    kind: 'declared',
    error: decoded,
    message: error.message === '' ? undefined : error.message,
    retryable: error.retryable,
    executed: error.executed,
  };
  return { ok: false, failure };
}

/** How a call ended, as the op's own types: its response, the error it declares, or the failure of the call. */
export function resultOf<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  completion: Completion,
): Result<Res, E> {
  if (completion.kind !== 'response') {
    return failedResultOf(spec, completion);
  }
  try {
    return { ok: true, value: fromBinary(spec.response, completion.payload) };
  } catch (error) {
    return unreadable(error instanceof Error ? error.message : error, completion);
  }
}
