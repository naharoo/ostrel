import { describe, expect, it } from 'vitest';

import type { CallDeps } from './call.js';
import { RawArgumentError, preparedRawCall, type RawCall } from './raw-call.js';

const OP = 'acme.orders.v1.Orders/Create';
const deps: CallDeps = { generateKey: () => 'made-key', generateRequestId: () => 'request-1' };

function prepared(call: Partial<RawCall> = {}) {
  return preparedRawCall({ op: OP, ...call }, deps);
}

describe('a raw call', () => {
  it('carries its payload as the bytes it was given and every field it names', () => {
    const { header, op, timeoutMs } = prepared({
      payload: new TextEncoder().encode('hello'),
      timeoutMs: 1_500,
      key: 'k-1',
      onBehalfOf: 'user-token',
      targetGroup: 'blue',
      metadata: { tenant: 'acme' },
      requestType: 'acme.orders.v1.CreateRequest',
    });
    expect(op).toBe(OP);
    expect(timeoutMs).toBe(1_500);
    expect(new TextDecoder().decode(header.payload)).toBe('hello');
    expect(header.metadata).toEqual({ tenant: 'acme' });
    expect(header).toMatchObject({
      op: OP,
      idempotencyKey: 'k-1',
      onBehalfOf: 'user-token',
      targetGroup: 'blue',
      metadata: { tenant: 'acme' },
      typeName: 'acme.orders.v1.CreateRequest',
      clientRequestId: 'request-1',
      timeout: { seconds: 1n, nanos: 500_000_000 },
    });
  });

  it('carries nothing it was not given', () => {
    const { header, timeoutMs, keyed } = prepared();
    expect(header).toMatchObject({
      payload: new Uint8Array(),
      idempotencyKey: '',
      onBehalfOf: '',
      targetGroup: '',
      typeName: '',
      descriptorHash: '',
    });
    expect(header.metadata).toEqual({});
    expect(header.timeout).toBeUndefined();
    expect(timeoutMs).toBeUndefined();
    expect(keyed).toBe(false);
  });

  it.each<[string, Partial<RawCall>, string, boolean]>([
    ['names no dedup', {}, '', false],
    ['names no dedup but a key', { key: 'k' }, 'k', false],
    ['deduplicates on the header and names no key', { dedup: 'header' }, '', false],
    ['deduplicates on the header and names a key', { dedup: 'header', key: 'k' }, 'k', true],
    ['requires a key and names none', { dedup: 'generated' }, 'made-key', true],
    ['requires a key and names one', { dedup: 'generated', key: 'k' }, 'k', true],
    ['takes its key from the request', { dedup: 'request' }, '', true],
  ])('that %s has the key %j and is submitted again: %j', (_what, call, key, keyed) => {
    const result = prepared(call);
    expect(result.header.idempotencyKey).toBe(key);
    expect(result.keyed).toBe(keyed);
  });

  it.each<[string, Partial<RawCall>, string]>([
    ['an op that does not parse', { op: 'not an op' }, '`not an op` is no op'],
    [
      'a timeout of no time',
      { timeoutMs: 0 },
      'the timeout of the call is not valid: a call timeout must be longer than no time at all',
    ],
    [
      'a timeout too long to travel',
      { timeoutMs: 1e15 },
      'the timeout of the call is not valid: a call timeout must be short enough to travel as a protobuf duration',
    ],
    ['an empty key', { key: '' }, 'the idempotency key of `acme.orders.v1.Orders/Create` is empty'],
    [
      'a group that is no name',
      { targetGroup: 'Blue' },
      'the target group of the call is not valid: group name must start with a lowercase ASCII letter or digit, found "B"',
    ],
    [
      'a metadata name Ostrel keeps',
      { metadata: { baggage: 'x' } },
      'the metadata name of the call is not valid: the name is one Ostrel keeps for itself and never forwards',
    ],
    [
      'an empty user token',
      { onBehalfOf: '' },
      'the user token of the call is not valid: a user token is empty',
    ],
    [
      'a user token with whitespace',
      { onBehalfOf: 'a b' },
      'the user token of the call is not valid: a user token contains whitespace',
    ],
  ])('is refused for %s before anything is sent', (_what, call, message) => {
    expect(() => prepared(call)).toThrow(new RawArgumentError(message));
  });
});
