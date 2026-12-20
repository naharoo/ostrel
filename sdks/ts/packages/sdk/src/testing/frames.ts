import { create, fromBinary, toBinary, type MessageInitShape } from '@bufbuild/protobuf';
import type { GenMessage } from '@bufbuild/protobuf/codegenv2';
import type { Message } from '@bufbuild/protobuf';
import { timestampFromMs } from '@bufbuild/protobuf/wkt';

import {
  Executed,
  InvokeServerFrameSchema,
  OutcomeCode,
  OutcomeSchema,
  type InvokeServerFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';

export const CALL_ID = 'c_01890a5d-ac96-774b-bcce-b302099a8057';

export function encodeOf<T extends Message>(
  schema: GenMessage<T>,
  init: MessageInitShape<GenMessage<T>>,
): Uint8Array {
  return toBinary(schema, create(schema, init));
}

export function decodeOf<T extends Message>(schema: GenMessage<T>, bytes: Uint8Array): T {
  return fromBinary(schema, bytes);
}

export function serverFrame(init: MessageInitShape<typeof InvokeServerFrameSchema>): Uint8Array {
  return encodeOf(InvokeServerFrameSchema, init);
}

export interface AcceptedOptions {
  readonly callId?: string;
  readonly deadlineMs?: number;
  readonly keepaliveMs?: number;
  readonly attached?: boolean;
}

export function accepted(options: AcceptedOptions = {}): Uint8Array {
  const keepalive = options.keepaliveMs;
  return serverFrame({
    frame: {
      case: 'accepted',
      value: {
        callId: options.callId ?? CALL_ID,
        deadline: timestampFromMs(options.deadlineMs ?? 4_000_000_000_000),
        attached: options.attached ?? false,
        ...(keepalive === undefined
          ? {}
          : {
              keepaliveInterval: {
                seconds: BigInt(Math.floor(keepalive / 1000)),
                nanos: (keepalive % 1000) * 1_000_000,
              },
            }),
      },
    },
  });
}

export function keepalive(): Uint8Array {
  return serverFrame({ frame: { case: 'keepalive', value: {} } });
}

export function progress(percent: number | undefined, message: string): Uint8Array {
  return serverFrame({ frame: { case: 'progress', value: { percent, message } } });
}

export function completed(payload: Uint8Array): Uint8Array {
  return serverFrame({
    frame: {
      case: 'final',
      value: {
        payload,
        outcome: create(OutcomeSchema, { code: OutcomeCode.OK, executed: Executed.YES }),
      },
    },
  });
}

export function ended(
  code: OutcomeCode,
  outcome: MessageInitShape<typeof OutcomeSchema> = {},
): Uint8Array {
  return serverFrame({
    frame: { case: 'final', value: { outcome: create(OutcomeSchema, { code, ...outcome }) } },
  });
}

export type { InvokeServerFrame };
