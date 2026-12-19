import { describe, expect, it } from 'vitest';

import { isCallId, groupNameError, isMetadataNameError, isOpId } from './ids.js';

describe('a call id', () => {
  it('is c_ and a lowercase hyphenated version 7 UUID', () => {
    expect(isCallId('c_01890a5d-ac96-774b-bcce-b302099a8057')).toBe(true);
  });

  it.each([
    '',
    'c_',
    'r_01890a5d-ac96-774b-bcce-b302099a8057',
    'c_01890A5D-AC96-774B-BCCE-B302099A8057',
    'c_01890a5d-ac96-474b-bcce-b302099a8057',
    'c_01890a5d-ac96-774b-7cce-b302099a8057',
    'c_01890a5dac96774bbcceb302099a8057',
    ' c_01890a5d-ac96-774b-bcce-b302099a8057',
  ])('is not %j', (text) => {
    expect(isCallId(text)).toBe(false);
  });
});

describe('an op id', () => {
  it('is a package that ends in a major version, a service, a slash and a method', () => {
    expect(isOpId('acme.orders.v1.Orders/Create')).toBe(true);
    expect(isOpId('p.v2beta1.S/M')).toBe(true);
  });

  it.each([
    '',
    'Orders/Create',
    'acme.orders.Orders/Create',
    'acme.orders.v1.Orders',
    'acme.orders.v1.Orders/',
    '/Create',
    'acme.orders.v1.Or ders/Create',
    'a..v1.S/M',
  ])('is not %j', (text) => {
    expect(isOpId(text)).toBe(false);
  });
});

describe('a group name', () => {
  it.each(['a', 'orders', 'a.b_c-d', '0x', 'a'.repeat(63)])('is %j', (text) => {
    expect(groupNameError(text)).toBeUndefined();
  });

  it.each([
    ['', 'group name is empty'],
    ['a'.repeat(64), 'group name is 64 bytes long, longer than 63'],
    ['-a', 'group name must start with a lowercase ASCII letter or digit, found "-"'],
    ['Abc', 'group name must start with a lowercase ASCII letter or digit, found "A"'],
    [
      'ab c',
      'group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, found " " at byte 2',
    ],
    [
      'aB',
      'group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, found "B" at byte 1',
    ],
  ])('is refused as %j: %s', (text, why) => {
    expect(groupNameError(text)).toBe(why);
  });
});

describe('a metadata name', () => {
  it.each(['x-trace', 'a', 'a.b_c-1'])('is %j', (text) => {
    expect(isMetadataNameError(text)).toBeUndefined();
  });

  it.each([
    ['', 'a metadata name is empty'],
    ['X-Trace', 'a metadata name must be lowercase'],
    ['a b', 'a metadata name must not contain " "'],
    ['a:b', 'a metadata name must not contain ":"'],
    ['authorization', 'the name is one Ostrel keeps for itself and never forwards'],
    ['traceparent', 'the name is one Ostrel keeps for itself and never forwards'],
    ['tracestate', 'the name is one Ostrel keeps for itself and never forwards'],
    ['baggage', 'the name is one Ostrel keeps for itself and never forwards'],
    ['ostrel-anything', 'the name is one Ostrel keeps for itself and never forwards'],
    ['grpc-timeout', 'the name is one Ostrel keeps for itself and never forwards'],
  ])('is refused as %j: %s', (text, why) => {
    expect(isMetadataNameError(text)).toBe(why);
  });
});
