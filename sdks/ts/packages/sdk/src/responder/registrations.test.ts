import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { handlers, unaryHandler, unaryOp, type DeclaredErrors, type OpSpec } from '../ops.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
  RegisterSchema,
  type CallStatus,
  type GetCallRequest,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import type { AttemptRef } from './attempt-ref.js';
import { CreditsError } from './credits.js';
import { handlerSetOf, type HandlerSet } from './handlers.js';
import { DEFAULT_DRAIN_TIMEOUT_MS, RegistrationError, type Draft } from './registration.js';
import { ChargeError, Registrations } from './registrations.js';

const HASH = `sha256:${'a'.repeat(64)}`;
const NO_ERRORS: DeclaredErrors<never> = { decode: () => undefined, encode: (error) => error };
const answer = (): Promise<CallStatus> => Promise.resolve(create(CallStatusSchema, {}));
const FIRST = 'r_01890a5d-ac96-774b-bcce-b302099a8057';
const SECOND = 'r_01890a5d-ac96-774b-bcce-b302099a8058';

function setOf(...ids: string[]): HandlerSet {
  return handlerSetOf(
    handlers(
      HASH,
      Uint8Array.from([1]),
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

function draft(changes: Partial<Draft> = {}): Draft {
  return {
    group: 'billing',
    capacity: 2,
    drainTimeoutMs: DEFAULT_DRAIN_TIMEOUT_MS,
    labels: [],
    ...changes,
  };
}

const orders = setOf('acme.v1.Orders/Create');
const feed = setOf('acme.v2.Feed/Watch');

function attempt(call: string): AttemptRef {
  return { callId: `c_${call}`, branch: '', attempt: 1 };
}

function two(): Registrations {
  return Registrations.of([
    { draft: draft({ capacity: 2 }), set: orders },
    { draft: draft({ capacity: 3 }), set: feed },
  ]);
}

function confirmed(registrations: Registrations): Registrations {
  registrations.confirm('registration', FIRST);
  registrations.confirm('registration-1', SECOND);
  return registrations;
}

describe('the registrations of a responder', () => {
  it('are refused at the first one at fault, named by its position from one and its group', () => {
    expect(() =>
      Registrations.of([
        { draft: draft(), set: orders },
        { draft: draft({ capacity: 0, group: 'other' }), set: feed },
      ]),
    ).toThrow(
      new RegistrationError(
        'registration 2 (group `other`): the capacity is no capacity: a capacity of zero serves no invocation',
      ),
    );
    expect(() => Registrations.of([{ draft: draft({ group: undefined }), set: orders }])).toThrow(
      new RegistrationError('registration 1: a responder serves in a group, and none was named'),
    );
  });

  it('are refused when one contract is registered twice in a group, naming both', () => {
    expect(() =>
      Registrations.of([
        { draft: draft(), set: orders },
        { draft: draft(), set: feed },
        { draft: draft(), set: setOf('acme.v1.Quotes/Price') },
      ]),
    ).toThrow(
      new RegistrationError(
        'the contract `acme.v1` is registered twice in the group `billing`, by registrations 1 and 3',
      ),
    );
  });

  it('may register one contract in two groups', () => {
    expect(
      Registrations.of([
        { draft: draft(), set: orders },
        { draft: draft({ group: 'other' }), set: orders },
      ]).length,
    ).toBe(2);
  });

  it('name themselves to the node by a reference per position, the first keeping the lone one', () => {
    const registers = two().freshRegisters();
    expect(registers.map((register) => register.regRef)).toEqual([
      'registration',
      'registration-1',
    ]);
    expect(registers[1]).toEqual(
      create(RegisterSchema, {
        regRef: 'registration-1',
        group: 'billing',
        ops: ['acme.v2.Feed/Watch'],
        capacity: 3,
        descriptorSet: Uint8Array.from([1]),
        descriptorHash: HASH,
      }),
    );
  });

  it('are ready once the node confirmed every one, and a reference nobody asked for confirms none', () => {
    const registrations = two();
    registrations.freshRegisters();
    expect(registrations.confirm('registration-1', SECOND)).toBe(1);
    expect(registrations.allConfirmed()).toBe(false);
    expect(registrations.confirm('nonsense', FIRST)).toBeUndefined();
    expect(registrations.allConfirmed()).toBe(false);
    expect(registrations.confirm('registration', FIRST)).toBe(0);
    expect(registrations.allConfirmed()).toBe(true);
    expect(registrations.regIds()).toEqual([FIRST, SECOND]);
    expect(registrations.confirmedIds()).toEqual([FIRST, SECOND]);
    expect(registrations.holds(FIRST)).toBe(true);
    expect(registrations.holds('r_other')).toBe(false);
  });

  it('are asked again by a resumed session only where the node does not hold them', () => {
    const registrations = confirmed(two());
    registrations.newSession();
    expect(registrations.confirmedIds()).toEqual([]);
    expect(registrations.regIds()).toEqual([FIRST, SECOND]);
    expect(registrations.resumed().map((register) => register.regId)).toEqual([FIRST, SECOND]);
    expect(registrations.unboundRegisters()).toEqual([]);
    expect(registrations.confirm('registration', FIRST)).toBe(0);
    expect(registrations.allConfirmed()).toBe(false);
  });

  it('forget every id a node gave them when the node holds none of them', () => {
    const registrations = confirmed(two());
    registrations.newSession();
    expect(registrations.freshRegisters().map((register) => register.regId)).toEqual(['', '']);
    expect(registrations.regIds()).toEqual([]);
    expect(registrations.resumed()).toEqual([]);
  });

  it('grant nothing until the node holds every one, then what each capacity leaves free', () => {
    const registrations = two();
    registrations.freshRegisters();
    registrations.confirm('registration', FIRST);
    expect(registrations.grants([])).toEqual([]);
    registrations.confirm('registration-1', SECOND);
    expect(registrations.grants([])).toEqual([
      { regId: FIRST, n: 2 },
      { regId: SECOND, n: 3 },
    ]);
    expect(registrations.grants([])).toEqual([]);
  });

  it('count each attempt in flight against the registration that took it', () => {
    const registrations = confirmed(two());
    registrations.grants([]);
    const taken = attempt('one');
    expect(registrations.charge(FIRST, taken)).toBe(0);
    expect(registrations.grants([taken])).toEqual([]);
    expect(registrations.ownedBy([0], taken)).toBe(true);
    expect(registrations.ownedBy([1], taken)).toBe(false);
    expect(registrations.grants([])).toEqual([{ regId: FIRST, n: 1 }]);
    expect(registrations.ownedBy([0], taken)).toBe(false);
  });

  it('charge an invocation to the registration it names, or to the only one when it names none', () => {
    const lone = Registrations.of([{ draft: draft(), set: orders }]);
    lone.freshRegisters();
    lone.confirm('registration', FIRST);
    lone.grants([]);
    expect(lone.charge(undefined, undefined)).toBe(0);
    const registrations = confirmed(two());
    registrations.grants([]);
    expect(registrations.charge(SECOND, undefined)).toBe(1);
  });

  it('refuse to charge an invocation to a registration not held, or to none of several', () => {
    const registrations = confirmed(two());
    registrations.grants([]);
    expect(() => registrations.charge('r_other', undefined)).toThrow(
      new ChargeError(
        'unknown',
        'the invocation names `r_other`, which this responder does not hold',
      ),
    );
    expect(() => registrations.charge(undefined, undefined)).toThrow(
      new ChargeError(
        'unroutable',
        'the invocation names no registration, and the responder holds several',
      ),
    );
  });

  it('refuse an invocation no credit was granted for, naming the registration it is no credit of', () => {
    const registrations = confirmed(two());
    expect(() => registrations.charge(FIRST, undefined)).toThrow(
      new ChargeError('unrequested', new CreditsError().message),
    );
  });

  it('hold a registration not confirmed in this session as a registration not held', () => {
    const registrations = confirmed(two());
    registrations.grants([]);
    registrations.newSession();
    expect(() => registrations.charge(FIRST, undefined)).toThrow(ChargeError);
  });

  it('serve an op through the registration that has it, and no other', () => {
    const registrations = two();
    expect(registrations.handler(0, 'acme.v1.Orders/Create')?.op).toBe('acme.v1.Orders/Create');
    expect(registrations.handler(0, 'acme.v2.Feed/Watch')).toBeUndefined();
    expect(registrations.handler(5, 'acme.v1.Orders/Create')).toBeUndefined();
    expect(registrations.group(1)).toBe('billing');
    expect(registrations.group(9)).toBeUndefined();
  });

  it('stop waiting for their handlers each at its own drain timeout, and the responder at the longest', () => {
    const registrations = Registrations.of([
      { draft: draft({ drainTimeoutMs: 1_000 }), set: orders },
      { draft: draft({ drainTimeoutMs: 5_000 }), set: feed },
    ]);
    expect(registrations.drainDeadlines(100)).toEqual([
      { index: 0, dueMs: 1_100 },
      { index: 1, dueMs: 5_100 },
    ]);
    expect(registrations.longestDrainTimeoutMs()).toBe(5_000);
  });

  it('name the contract and group of a registration the node refused', () => {
    const registrations = two();
    expect(registrations.refused('registration-1')).toEqual({
      contract: 'acme.v2',
      group: 'billing',
    });
    expect(registrations.refused('nonsense')).toBeUndefined();
  });
});
