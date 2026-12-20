import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { handlers, unaryHandler, unaryOp, type DeclaredErrors, type OpSpec } from '../ops.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
  RegisterSchema,
  type CallStatus,
  type GetCallRequest,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { HandlerSet, handlerSetOf } from './handlers.js';
import {
  DEFAULT_DRAIN_TIMEOUT_MS,
  REG_REF,
  Registration,
  RegistrationError,
  type Draft,
} from './registration.js';

const HASH = `sha256:${'a'.repeat(64)}`;
const DESCRIPTORS = Uint8Array.from([1, 2, 3]);
const NO_ERRORS: DeclaredErrors<never> = { decode: () => undefined, encode: (error) => error };
const answer = (): Promise<CallStatus> => Promise.resolve(create(CallStatusSchema, {}));

function setOf(...ids: string[]): HandlerSet {
  return handlerSetOf(
    handlers(
      HASH,
      DESCRIPTORS,
      ids.map((id) => {
        const spec: OpSpec<GetCallRequest, CallStatus, never> = {
          id,
          contentHash: HASH,
          requestType: 'ostrel.gateway.v1.GetCallRequest',
          request: GetCallRequestSchema,
          response: CallStatusSchema,
          errors: NO_ERRORS,
        };
        return unaryHandler(unaryOp(spec), answer);
      }),
    ),
  );
}

const SET = setOf('acme.v1.Orders/Create', 'acme.v1.Orders/Cancel', 'acme.v1.Quotes/Price');

function draft(changes: Partial<Draft> = {}): Draft {
  return {
    group: 'billing',
    capacity: 8,
    drainTimeoutMs: DEFAULT_DRAIN_TIMEOUT_MS,
    labels: [],
    ...changes,
  };
}

describe('the registration of a responder', () => {
  it('serves every op of its handlers in op order unless told to serve fewer', () => {
    const registration = Registration.of(draft(), SET);
    expect(registration.ops).toEqual([
      'acme.v1.Orders/Cancel',
      'acme.v1.Orders/Create',
      'acme.v1.Quotes/Price',
    ]);
    expect(registration.contract).toBe('acme.v1');
    expect(registration.group).toBe('billing');
    expect(registration.capacity).toBe(8);
    expect(registration.drainTimeoutMs).toBe(30_000);
  });

  it('serves the ops it narrows to, whatever order they are named in', () => {
    const registration = Registration.of(
      draft({ only: ['acme.v1.Quotes/Price', 'acme.v1.Orders/Cancel'] }),
      SET,
    );
    expect(registration.ops).toEqual(['acme.v1.Orders/Cancel', 'acme.v1.Quotes/Price']);
  });

  it('is the Register frame the node reads, which names the registration by its id when a resume keeps it', () => {
    const registration = Registration.of(
      draft({
        labels: [
          ['zone', 'eu'],
          ['pod', 'a'],
        ],
      }),
      SET,
    );
    const expected = {
      regRef: REG_REF,
      regId: '',
      group: 'billing',
      ops: ['acme.v1.Orders/Cancel', 'acme.v1.Orders/Create', 'acme.v1.Quotes/Price'],
      capacity: 8,
      descriptorSet: DESCRIPTORS,
      descriptorHash: HASH,
      labels: { zone: 'eu', pod: 'a' },
    };
    expect(registration.toWire(undefined)).toEqual(create(RegisterSchema, expected));
    expect(registration.toWire('r_x')).toEqual(
      create(RegisterSchema, { ...expected, regId: 'r_x' }),
    );
  });

  it.each([
    [{ group: undefined }, 'a responder serves in a group, and none was named'],
    [
      { group: 'Billing' },
      '`Billing` is no group name: group name must start with a lowercase ASCII letter or digit, found "B"',
    ],
    [{ capacity: undefined }, 'a responder needs a capacity, and none was set'],
    [{ capacity: 0 }, 'the capacity is no capacity: a capacity of zero serves no invocation'],
    [{ only: [] }, '`only` names no op'],
    [
      { only: ['Orders'] },
      '`Orders` is no op id: OpId must separate the service from the method with `/`',
    ],
    [{ only: ['acme.v1.Orders/Missing'] }, 'the handlers serve no op `acme.v1.Orders/Missing`'],
    [
      { only: ['acme.v1.Orders/Create', 'acme.v1.Orders/Create'] },
      '`only` names the op `acme.v1.Orders/Create` twice',
    ],
    [{ labels: [['', 'x']] }, 'an instance label has no name'],
  ] satisfies [Partial<Draft>, string][])('is refused for the draft %j', (changes, why) => {
    expect(() => Registration.of(draft(changes), SET)).toThrow(new RegistrationError(why));
  });

  it('is refused when its ops belong to two contracts', () => {
    const mixed = setOf('acme.v1.Orders/Create', 'other.v2.Orders/Create');
    expect(() => Registration.of(draft(), mixed)).toThrow(
      new RegistrationError(
        'the ops of one registration belong to two contracts, `acme.v1` and `other.v2`',
      ),
    );
  });

  it('may serve the ops of one contract of a set that names two, when it narrows to one', () => {
    const mixed = setOf('acme.v1.Orders/Create', 'other.v2.Orders/Create');
    expect(Registration.of(draft({ only: ['other.v2.Orders/Create'] }), mixed).contract).toBe(
      'other.v2',
    );
  });
});

describe('the drain timeout of a registration', () => {
  it.each([-1, 1.5, Number.NaN, Number.POSITIVE_INFINITY])(
    'is refused where it is %s milliseconds',
    (drainTimeoutMs) => {
      expect(() => Registration.of(draft({ drainTimeoutMs }), SET)).toThrow(
        new RegistrationError(
          `the drain timeout is no whole number of milliseconds from zero: ${String(drainTimeoutMs)}`,
        ),
      );
    },
  );

  it('is kept as it was given, zero included', () => {
    expect(Registration.of(draft({ drainTimeoutMs: 0 }), SET).drainTimeoutMs).toBe(0);
    expect(Registration.of(draft({ drainTimeoutMs: 1_500 }), SET).drainTimeoutMs).toBe(1_500);
  });
});

describe('a registration of handlers that serve no op', () => {
  it('is refused as one that names no op, where the set holds none', () => {
    const empty = new HandlerSet(HASH, DESCRIPTORS, new Map());
    expect(() => Registration.of(draft(), empty)).toThrow(
      new RegistrationError('`only` names no op'),
    );
  });
});

describe('the order of the ops a registration lists, which is the order of Rust', () => {
  const set = setOf('a.v1.sub.v1.Svc/M', 'a.v1.zed/M', 'a.v1.Svc/M');
  const wanted = ['a.v1.Svc/M', 'a.v1.zed/M', 'a.v1.sub.v1.Svc/M'];

  it('is that of the package, where it serves every op', () => {
    expect(Registration.of(draft(), set).ops).toEqual(wanted);
  });

  it('is that of the package, where it narrows to some', () => {
    const registration = Registration.of(
      draft({ only: ['a.v1.sub.v1.Svc/M', 'a.v1.Svc/M', 'a.v1.zed/M'] }),
      set,
    );
    expect(registration.ops).toEqual(wanted);
  });
});

describe('the order of the labels of a Register, which is that of the bytes of their UTF-8', () => {
  it('puts U+FF04, whose UTF-8 is EF BC 84, before U+1F600, whose UTF-8 is F0 9F 98 80, which UTF-16 orders the other way', () => {
    const registration = Registration.of(
      draft({
        labels: [
          ['\u{1f600}', 'grinning face'],
          ['\u{ff04}', 'fullwidth dollar sign'],
          ['b', 'b'],
          ['a', 'a'],
        ],
      }),
      SET,
    );
    const onTheWire = fromBinary(
      RegisterSchema,
      toBinary(RegisterSchema, registration.toWire(undefined)),
    );
    expect(Object.keys(onTheWire.labels)).toEqual(['a', 'b', '\u{ff04}', '\u{1f600}']);
  });
});
