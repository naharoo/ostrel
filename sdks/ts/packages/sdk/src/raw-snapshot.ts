import { failureOfCompletion, type Completion } from './outcome.js';
import { cancelReasonOf } from './handle.js';
import { RawArgumentError } from './raw-call.js';
import type { RawCompletion, RawSnapshot } from './raw.js';
import type { CallSnapshot } from './snapshot.js';

export function completionOf(completion: Completion): RawCompletion {
  switch (completion.kind) {
    case 'response':
      return { kind: 'response', payload: new Uint8Array(completion.payload) };
    case 'declared': {
      const { error } = completion;
      return {
        kind: 'declared',
        type: error.typeName,
        payload: new Uint8Array(error.payload),
        retryable: error.retryable,
        message: error.message,
        executed: error.executed,
      };
    }
    case 'failed':
      return { kind: 'failed', failure: failureOfCompletion(completion.failure) };
  }
}

export function snapshotOf(snapshot: CallSnapshot): RawSnapshot {
  return {
    callId: snapshot.callId,
    op: snapshot.op,
    state: snapshot.state,
    cancelRequested: snapshot.cancelRequested,
    completion: snapshot.completion === undefined ? undefined : completionOf(snapshot.completion),
  };
}

/** The reason of a cancel, or the refusal of one the gateway could not keep. */
export function reasonOf(reason: string | undefined): string | undefined {
  if (reason === undefined) {
    return undefined;
  }
  try {
    return cancelReasonOf(reason);
  } catch (error) {
    throw new RawArgumentError((error as RangeError).message);
  }
}
