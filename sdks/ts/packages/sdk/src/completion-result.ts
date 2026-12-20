import { fromBinary, type Message } from '@bufbuild/protobuf';

import { Failure, Interruption, failureOfCompletion, type Completion } from './outcome.js';
import type { OpSpec } from './ops.js';
import type { CallFailure, Result } from './result.js';
import type { Executed } from './codes.js';

/** What a decoder that failed said, whatever it threw. */
export function reasonOf(thrown: unknown): string {
  return thrown instanceof Error ? thrown.message : String(thrown);
}

export function failed<E>(failure: Failure): Result<never, E> {
  return { ok: false, failure: failureOfCompletion(failure) };
}

function unreadable<E>(reason: string, executed: Executed): Result<never, E> {
  return failed(Failure.interrupted(Interruption.unreadableResponse(reason, executed)));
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
    return unreadable(reasonOf(cause), error.executed);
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

/** The response a payload carries, read as the op reads it. */
export function responseOf<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  payload: Uint8Array,
): Res {
  return spec.decodeResponse === undefined
    ? fromBinary(spec.response, payload)
    : spec.decodeResponse(payload);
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
    return { ok: true, value: responseOf(spec, completion.payload) };
  } catch (error) {
    return unreadable(reasonOf(error), completion.executed);
  }
}
