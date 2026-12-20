import { describe, expect, it } from 'vitest';

import { prepareCall, type CallDeps } from './call.js';
import { Failure, Interruption } from './outcome.js';
import { endedBy } from './testing/failures.js';
import { unaryOp, type CallOptions, type DeclaredErrors, type OpSpec } from './ops.js';
import {
  CallHeaderSchema,
  CallStatusSchema,
  GetCallRequestSchema,
  type CallStatus,
  type GetCallRequest,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { create, toBinary } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';

const NO_ERRORS: DeclaredErrors<never> = { decode: () => undefined, encode: (error) => error };
const ID = 'acme.orders.v1.Orders/Create';

type Spec = OpSpec<GetCallRequest, CallStatus, never>;

function spec(change: Partial<Spec> = {}): Spec {
  return {
    id: ID,
    contentHash: 'sha256:abc',
    requestType: 'ostrel.gateway.v1.GetCallRequest',
    request: GetCallRequestSchema,
    response: CallStatusSchema,
    errors: NO_ERRORS,
    ...change,
  };
}

const deps: CallDeps = {
  generateKey: () => 'generated-key',
  generateRequestId: () => 'request-id-1',
};
const request = create(GetCallRequestSchema, { callId: 'c_x' });

function prepare(
  change: Partial<Spec> = {},
  options?: CallOptions,
  message = request,
): ReturnType<typeof prepareCall> {
  return prepareCall(unaryOp(spec(change)), message, options, deps);
}

function refusal(change: Partial<Spec>, options?: CallOptions, message = request): string {
  try {
    prepare(change, options, message);
  } catch (error) {
    if (error instanceof Interruption) {
      const failure = Failure.interrupted(error);
      expect(failure).toEqual(endedBy(error, 'REJECTED', 'no', 'INVALID_ARGUMENT'));
      return error.message;
    }
    throw error;
  }
  throw new Error('the call was prepared, though it was to be refused');
}

describe('the call of an op', () => {
  it('carries the op, the request and what the stub says of both, and nothing the caller left alone', () => {
    const { header, keyed, timeoutMs } = prepare();
    expect(header).toEqual(
      create(CallHeaderSchema, {
        op: ID,
        payload: toBinary(GetCallRequestSchema, request),
        typeName: 'ostrel.gateway.v1.GetCallRequest',
        descriptorHash: 'sha256:abc',
        clientRequestId: 'request-id-1',
      }),
    );
    expect([header.timeout, header.trace, keyed, timeoutMs]).toEqual([
      undefined,
      undefined,
      false,
      undefined,
    ]);
  });

  it('carries every option the caller tightens', () => {
    const { header, timeoutMs } = prepare(
      { targetsGroup: true, keying: 'header' },
      {
        onBehalfOf: 'header.body.signature',
        timeoutMs: 2_500.5,
        targetGroup: 'billing',
        idempotencyKey: 'order-7',
        metadata: { 'x-trace': 'a', 'x-other': 'b' },
      },
    );
    expect(header).toEqual(
      create(CallHeaderSchema, {
        op: ID,
        payload: toBinary(GetCallRequestSchema, request),
        typeName: 'ostrel.gateway.v1.GetCallRequest',
        descriptorHash: 'sha256:abc',
        clientRequestId: 'request-id-1',
        onBehalfOf: 'header.body.signature',
        timeout: { seconds: 2n, nanos: 500_500_000 },
        targetGroup: 'billing',
        idempotencyKey: 'order-7',
        metadata: { 'x-trace': 'a', 'x-other': 'b' },
      }),
    );
    expect(timeoutMs).toBe(2_500.5);
  });
});

describe('the key of a call', () => {
  it('is generated where the op wants a generated key and the caller named none', () => {
    const { header, keyed } = prepare({ atLeastOnce: true, keying: 'generated' });
    expect([header.idempotencyKey, keyed]).toEqual(['generated-key', true]);
  });

  it('is the one the caller named where the op wants a generated key', () => {
    const { header, keyed } = prepare(
      { atLeastOnce: true, keying: 'generated' },
      { idempotencyKey: 'mine' },
    );
    expect([header.idempotencyKey, keyed]).toEqual(['mine', true]);
  });

  it('is named by the caller where the op takes it from the header, and is not made up', () => {
    expect(prepare({ keying: 'header' }).header.idempotencyKey).toBe('');
    expect(prepare({ keying: 'header' }, { idempotencyKey: 'k' }).header.idempotencyKey).toBe('k');
  });

  it('is the field of the request where the op is keyed by its request, which is why the call may be submitted again', () => {
    const keyField = {
      path: 'call_id',
      isEmpty: (message: GetCallRequest): boolean => message.callId === '',
    };
    const { header, keyed } = prepare({ atLeastOnce: true, keying: 'request', keyField });
    expect([header.idempotencyKey, keyed]).toEqual(['', true]);
  });

  it('is a reason to submit a call again where the op delivers at least once and a key is named or sent', () => {
    expect(prepare({ atLeastOnce: true, keying: 'header' }, { idempotencyKey: 'k' }).keyed).toBe(
      true,
    );
    expect(prepare({ atLeastOnce: true, keying: 'generated' }, { idempotencyKey: 'k' }).keyed).toBe(
      true,
    );
    const keyField = {
      path: 'call_id',
      isEmpty: (message: GetCallRequest): boolean => message.callId === '',
    };
    expect(prepare({ atLeastOnce: true, keying: 'request', keyField }).keyed).toBe(true);
  });

  it('is no reason to submit a call again where the op delivers at least once and no key is named', () => {
    expect(prepare({ atLeastOnce: true, keying: 'header' }).keyed).toBe(false);
    expect(prepare({ atLeastOnce: true }).keyed).toBe(false);
  });

  it('is no reason to submit a call again unless the op delivers at least once', () => {
    expect(prepare({ keying: 'generated' }).keyed).toBe(false);
    expect(prepare({ keying: 'header' }, { idempotencyKey: 'k' }).keyed).toBe(false);
    expect(prepare({ keying: 'request' }).keyed).toBe(false);
  });

  it('is refused where the field of the request that is the key is empty', () => {
    const keyField = {
      path: 'call_id',
      isEmpty: (message: GetCallRequest): boolean => message.callId === '',
    };
    expect(
      refusal(
        { atLeastOnce: true, keying: 'request', keyField },
        undefined,
        create(GetCallRequestSchema, {}),
      ),
    ).toBe(
      `the sdk refused the request before sending it: the idempotency key field \`call_id\` of \`${ID}\` is empty`,
    );
  });

  it('is refused where the field of the request that is the key is empty, whatever the op does with it', () => {
    const keyField = {
      path: 'call_id',
      isEmpty: (message: GetCallRequest): boolean => message.callId === '',
    };
    expect(refusal({ keyField }, undefined, create(GetCallRequestSchema, {}))).toContain(
      'the idempotency key field `call_id`',
    );
  });

  const NOT_NAMEABLE = `the sdk refused the request before sending it: an idempotency key cannot be named: the op \`${ID}\` does not take its key from the call's header`;

  it('is refused where the caller names one for an op that takes no key', () => {
    expect(refusal({}, { idempotencyKey: 'k' })).toBe(NOT_NAMEABLE);
  });

  it('is refused where the caller names one for an op keyed by its request', () => {
    expect(refusal({ keying: 'request' }, { idempotencyKey: 'k' })).toBe(NOT_NAMEABLE);
  });

  it.each(['header', 'generated'] as const)(
    'is refused where the caller names it and names it empty for a %s key',
    (keying) => {
      expect(refusal({ keying }, { idempotencyKey: '' })).toBe(
        `the sdk refused the request before sending it: the idempotency key of \`${ID}\` is empty`,
      );
    },
  );

  it('is refused for a key on an op that takes none before anything about the key being empty is said', () => {
    expect(refusal({}, { idempotencyKey: '' })).toContain('an idempotency key cannot be named');
  });
});

describe('the options of a call that are refused', () => {
  it('names a target group the op does not take', () => {
    expect(refusal({}, { targetGroup: 'billing' })).toBe(
      `the sdk refused the request before sending it: a target group cannot be named: the op \`${ID}\` does not dispatch to a named group`,
    );
  });

  it.each([
    ['', 'group name is empty'],
    ['Billing', 'group name must start with a lowercase ASCII letter or digit, found "B"'],
  ])('names a target group that is no group name: %j', (name, why) => {
    expect(refusal({ targetsGroup: true }, { targetGroup: name })).toBe(
      `the sdk refused the request before sending it: the target group of the call is not valid: ${why}`,
    );
  });

  it.each([
    ['', 'a user token is empty'],
    ['a b', 'a user token contains whitespace'],
    ['a\nb', 'a user token contains whitespace'],
  ])('names a user token that is no token: %j', (token, why) => {
    expect(refusal({}, { onBehalfOf: token })).toBe(
      `the sdk refused the request before sending it: the user token of the call is not valid: ${why}`,
    );
  });

  it.each([0, -1, Number.NaN, Number.NEGATIVE_INFINITY])('names a timeout of %s', (timeoutMs) => {
    expect(refusal({}, { timeoutMs })).toBe(
      'the sdk refused the request before sending it: the timeout of the call is not valid: a call timeout must be longer than no time at all',
    );
  });

  it.each([Number.POSITIVE_INFINITY, 315_576_000_000_001])(
    'names a timeout of %s that no protobuf duration holds',
    (timeoutMs) => {
      expect(refusal({}, { timeoutMs })).toBe(
        'the sdk refused the request before sending it: the timeout of the call is not valid: a call timeout must be short enough to travel as a protobuf duration',
      );
    },
  );

  it('names a timeout of the longest protobuf duration', () => {
    expect(prepare({}, { timeoutMs: 315_576_000_000_000 }).header.timeout).toEqual(
      create(DurationSchema, { seconds: 315_576_000_000n }),
    );
  });

  it.each([
    ['', 'a metadata name is empty'],
    ['X-Trace', 'a metadata name must be lowercase'],
    ['authorization', 'the name is one Ostrel keeps for itself and never forwards'],
  ])('names metadata that is none: %j', (name, why) => {
    expect(refusal({}, { metadata: { [name]: 'v' } })).toBe(
      `the sdk refused the request before sending it: the metadata name of the call is not valid: ${why}`,
    );
  });
});

describe('the ids of a call', () => {
  it('are made when the caller gives none: a key that is a UUID and a request id that is a UUID of version 7', () => {
    const made = prepareCall(
      unaryOp(spec({ atLeastOnce: true, keying: 'generated' })),
      request,
      undefined,
    );
    expect(made.header.idempotencyKey).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
    expect(made.header.clientRequestId).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
    expect(prepareCall(unaryOp(spec()), request, undefined).header.clientRequestId).not.toBe(
      made.header.clientRequestId,
    );
  });
});
