import { create } from '@bufbuild/protobuf';

import { DEFAULT_DEPS, timeoutError, type CallDeps, type PreparedCall } from './call.js';
import { durationOfMs } from './duration.js';
import { groupNameError, isMetadataNameError, isOpId } from './ids.js';
import { CallHeaderSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

/** How the contract of an op treats an idempotency key; what a generated stub knows and a hand-made call must say. */
export type Dedup = 'header' | 'generated' | 'request';

/** A call of an op named by its id, with a payload that is whatever bytes the caller gives. */
export interface RawCall {
  readonly op: string;
  readonly payload?: Uint8Array;
  readonly timeoutMs?: number;
  readonly key?: string;
  readonly dedup?: Dedup;
  readonly onBehalfOf?: string;
  readonly targetGroup?: string;
  readonly metadata?: Readonly<Record<string, string>>;
  readonly requestType?: string;
}

/** Why an argument was refused before anything was sent. */
export class RawArgumentError extends Error {
  override readonly name = 'RawArgumentError';
}

function refuse(message: string): never {
  throw new RawArgumentError(message);
}

/**
 * The call, ready to be sent, or a {@link RawArgumentError} where an argument cannot be sent. A key the call names is
 * always sent; the call is submitted again after a break before acceptance only where `dedup` says the node can
 * recognise it.
 */
export function preparedRawCall(call: RawCall, deps: CallDeps = DEFAULT_DEPS): PreparedCall {
  if (!isOpId(call.op)) {
    refuse(`\`${call.op}\` is no op`);
  }
  if (call.timeoutMs !== undefined) {
    const why = timeoutError(call.timeoutMs);
    if (why !== undefined) {
      refuse(`the timeout of the call is not valid: ${why}`);
    }
  }
  if (call.key === '') {
    refuse(`the idempotency key of \`${call.op}\` is empty`);
  }
  const key = call.key ?? (call.dedup === 'generated' ? deps.generateKey() : '');
  if (call.onBehalfOf !== undefined) {
    if (call.onBehalfOf === '') {
      refuse('the user token of the call is not valid: a user token is empty');
    }
    if (/\s/u.test(call.onBehalfOf)) {
      refuse('the user token of the call is not valid: a user token contains whitespace');
    }
  }
  if (call.targetGroup !== undefined) {
    const why = groupNameError(call.targetGroup);
    if (why !== undefined) {
      refuse(`the target group of the call is not valid: ${why}`);
    }
  }
  const metadata = call.metadata ?? {};
  for (const name of Object.keys(metadata)) {
    const why = isMetadataNameError(name);
    if (why !== undefined) {
      refuse(`the metadata name of the call is not valid: ${why}`);
    }
  }
  return {
    op: call.op,
    header: create(CallHeaderSchema, {
      op: call.op,
      payload: call.payload ?? new Uint8Array(),
      onBehalfOf: call.onBehalfOf ?? '',
      idempotencyKey: key,
      timeout: call.timeoutMs === undefined ? undefined : durationOfMs(call.timeoutMs),
      targetGroup: call.targetGroup ?? '',
      metadata: { ...metadata },
      clientRequestId: deps.generateRequestId(),
      typeName: call.requestType ?? '',
    }),
    keyed:
      call.dedup === 'generated' ||
      call.dedup === 'request' ||
      (call.dedup === 'header' && key !== ''),
    timeoutMs: call.timeoutMs,
  };
}
