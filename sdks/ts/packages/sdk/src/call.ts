import { create, toBinary, type Message } from '@bufbuild/protobuf';
import type { GenMessage } from '@bufbuild/protobuf/codegenv2';

import { durationOfMs } from './duration.js';
import { groupNameError, isMetadataNameError } from './ids.js';
import type { Op, CallOptions, OpShape } from './ops.js';
import { Interruption } from './outcome.js';
import { CallHeaderSchema, type CallHeader } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

const MAX_TIMEOUT_MS = 315_576_000_000_000;

/** Where the ids of a call come from; a test fixes them. */
export interface CallDeps {
  readonly generateKey: () => string;
  readonly generateRequestId: () => string;
  /**
   * The bytes of a message. The node tells a repeated item from a new one by the bytes it received, so an item is
   * serialised once and those bytes are what every sending of it carries; a test makes a second serialisation visible.
   */
  readonly serialize?: <T extends Message>(schema: GenMessage<T>, message: T) => Uint8Array;
}

/** The serialiser a call of `deps` uses. */
export function serializerOf(deps: CallDeps | undefined): NonNullable<CallDeps['serialize']> {
  return deps?.serialize ?? toBinary;
}

/** A UUID of version 7: the time in milliseconds, then random bits. */
export function uuidV7(nowMs: number, random: Uint8Array): string {
  const bytes = new Uint8Array(16);
  bytes.set(random.subarray(0, 10), 6);
  let remaining = BigInt(Math.floor(nowMs));
  for (let at = 5; at >= 0; at -= 1) {
    bytes[at] = Number(remaining & 0xffn);
    remaining >>= 8n;
  }
  bytes[6] = 0x70 | ((bytes[6] ?? 0) & 0x0f);
  bytes[8] = 0x80 | ((bytes[8] ?? 0) & 0x3f);
  const hex = Buffer.from(bytes).toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export const DEFAULT_DEPS: CallDeps = {
  generateKey: () => crypto.randomUUID(),
  generateRequestId: () => uuidV7(Date.now(), crypto.getRandomValues(new Uint8Array(10))),
};

/** A call of an op with what its caller tightened, ready to be sent. */
export interface PreparedCall {
  readonly op: string;
  readonly header: CallHeader;
  /** Whether the op delivers at least once and a key is sent, which is the only kind of call the sdk submits again. */
  readonly keyed: boolean;
  readonly timeoutMs: number | undefined;
}

/** Why a timeout of `ms` milliseconds cannot be sent, if it cannot. */
export function timeoutError(ms: number): string | undefined {
  if (!(ms > 0)) {
    return 'a call timeout must be longer than no time at all';
  }
  return ms > MAX_TIMEOUT_MS
    ? 'a call timeout must be short enough to travel as a protobuf duration'
    : undefined;
}

function refuse(detail: string): never {
  throw Interruption.invalidRequest(detail);
}

/**
 * The call of `op` for `request` (a stream that opens with no first item has none), or the {@link Interruption} that refuses it before anything is sent: a key field that
 * is empty, a key named for an op that takes none from the header, a target group for an op that has none, and a user
 * token, a timeout or a metadata name that cannot be sent.
 */
export function prepareCall<Req extends Message, Res extends Message, E>(
  op: Op<Req, Res, E, OpShape>,
  request: Req | undefined,
  options: CallOptions | undefined,
  deps: CallDeps = DEFAULT_DEPS,
): PreparedCall {
  const { spec } = op;
  if (request !== undefined && spec.keyField?.isEmpty(request) === true) {
    refuse(`the idempotency key field \`${spec.keyField.path}\` of \`${spec.id}\` is empty`);
  }
  const takesHeaderKey = spec.keying === 'header' || spec.keying === 'generated';
  let key = '';
  if (options?.idempotencyKey !== undefined) {
    if (!takesHeaderKey) {
      refuse(
        `an idempotency key cannot be named: the op \`${spec.id}\` does not take its key from the call's header`,
      );
    }
    if (options.idempotencyKey === '') {
      refuse(`the idempotency key of \`${spec.id}\` is empty`);
    }
    key = options.idempotencyKey;
  } else if (spec.keying === 'generated') {
    key = deps.generateKey();
  }
  const user = options?.onBehalfOf ?? '';
  if (options?.onBehalfOf !== undefined) {
    if (user === '') {
      refuse('the user token of the call is not valid: a user token is empty');
    }
    if (/\s/u.test(user)) {
      refuse('the user token of the call is not valid: a user token contains whitespace');
    }
  }
  const timeoutMs = options?.timeoutMs;
  if (timeoutMs !== undefined) {
    const why = timeoutError(timeoutMs);
    if (why !== undefined) {
      refuse(`the timeout of the call is not valid: ${why}`);
    }
  }
  const group = options?.targetGroup;
  if (group !== undefined) {
    if (spec.targetsGroup !== true) {
      refuse(
        `a target group cannot be named: the op \`${spec.id}\` does not dispatch to a named group`,
      );
    }
    const why = groupNameError(group);
    if (why !== undefined) {
      refuse(`the target group of the call is not valid: ${why}`);
    }
  }
  const metadata = options?.metadata ?? {};
  for (const name of Object.keys(metadata)) {
    const why = isMetadataNameError(name);
    if (why !== undefined) {
      refuse(`the metadata name of the call is not valid: ${why}`);
    }
  }
  return {
    op: spec.id,
    header: create(CallHeaderSchema, {
      op: spec.id,
      payload: request === undefined ? undefined : serializerOf(deps)(spec.request, request),
      onBehalfOf: user,
      idempotencyKey: key,
      timeout: timeoutMs === undefined ? undefined : durationOfMs(timeoutMs),
      targetGroup: group ?? '',
      metadata: { ...metadata },
      descriptorHash: spec.contentHash,
      clientRequestId: deps.generateRequestId(),
      typeName: spec.requestType,
    }),
    keyed:
      spec.atLeastOnce === true &&
      (spec.keying === 'generated' || spec.keying === 'request' || key !== ''),
    timeoutMs,
  };
}
