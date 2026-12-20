import { create, toBinary } from '@bufbuild/protobuf';
import { BytesValueSchema, type BytesValue } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';

import { reasonOf, resultOf } from './completion-result.js';
import type { OpSpec } from './ops.js';
import { ostrelFailure } from './testing/failures.js';

describe('what a decoder that failed said', () => {
  it('is the message of an error, and the text of anything else it threw', () => {
    expect(reasonOf(new Error('truncated'))).toBe('truncated');
    expect(reasonOf('truncated')).toBe('truncated');
    expect(reasonOf(7)).toBe('7');
  });
});

const TEXT = new TextEncoder().encode('hello');

function specOf(decodeResponse?: OpSpec<BytesValue, BytesValue, never>['decodeResponse']) {
  const spec: OpSpec<BytesValue, BytesValue, never> = {
    id: 'acme.raw.v1.Raw/Echo',
    contentHash: '',
    requestType: '',
    request: BytesValueSchema,
    response: BytesValueSchema,
    errors: {
      decode: () => undefined,
      encode: () => ({ typeName: '', payload: new Uint8Array() }),
    },
    ...(decodeResponse === undefined ? {} : { decodeResponse }),
  };
  return spec;
}

const response = (payload: Uint8Array) => ({ kind: 'response', payload, executed: 'yes' }) as const;

describe('the response of a call as its op reads it', () => {
  it('is decoded by the op decoder where the op names one, and the payload need not be a protobuf message', () => {
    const decoded = resultOf(
      specOf((payload) => create(BytesValueSchema, { value: payload })),
      response(TEXT),
    );
    expect(decoded).toEqual({ ok: true, value: create(BytesValueSchema, { value: TEXT }) });
  });

  it('is decoded as protobuf where the op names no decoder, and a payload that is none is unreadable', () => {
    const wire = toBinary(
      BytesValueSchema,
      create(BytesValueSchema, { value: Uint8Array.of(1, 2) }),
    );
    expect(resultOf(specOf(), response(wire))).toEqual({
      ok: true,
      value: create(BytesValueSchema, { value: Uint8Array.of(1, 2) }),
    });
    const unreadable = resultOf(specOf(), response(TEXT));
    expect(unreadable.ok).toBe(false);
  });

  it('is unreadable, with the execution the outcome carried, where the op decoder throws', () => {
    const decoded = resultOf(
      specOf(() => {
        throw new Error('not a response');
      }),
      response(TEXT),
    );
    expect(decoded).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'INTERNAL',
        executed: 'yes',
        detail: 'the result the responder sent cannot be read: not a response',
        detailCode: 'INVALID_RESPONSE',
        interruption: { kind: 'unreadable_response', cause: undefined },
      }),
    });
  });
});
