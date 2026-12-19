import { describe, expect, it } from 'vitest';

import { isCallId, groupNameError, isMetadataNameError, isOpId, readOpId } from './ids.js';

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

  it.each(['v1', 'v9', 'v10', 'v123', 'v1alpha1', 'v2beta1', 'v3alpha12', 'v1beta99'])(
    'has the major version %s',
    (version) => {
      expect(isOpId(`a.${version}.S/M`)).toBe(true);
    },
  );

  it.each([
    'v0',
    'v01',
    'v10x',
    'v1alpha',
    'v1alpha0',
    'v1beta01',
    'v1gamma1',
    'V1',
    'v',
    '1',
    'v-1',
  ])('is not an op id where the version is %s, which Rust refuses', (version) => {
    expect(isOpId(`a.${version}.S/M`)).toBe(false);
  });

  it('reads the parts as Rust splits them: at the first slash, then at the last dot before it', () => {
    expect(readOpId('acme.orders.v1.Orders/Create')).toEqual({
      ok: true,
      parts: { package: 'acme.orders.v1', service: 'Orders', method: 'Create' },
    });
    expect(readOpId('a.v1.sub.v2.Svc_1/_M')).toEqual({
      ok: true,
      parts: { package: 'a.v1.sub.v2', service: 'Svc_1', method: '_M' },
    });
  });

  it.each([
    ['', 'OpId is empty'],
    ['a.v1.S', 'OpId must separate the service from the method with `/`'],
    ['a.v1.S/', 'OpId has no method after `/`'],
    ['S/M', 'OpId has no package before the service'],
    ['.S/M', 'OpId has no package before the service'],
    ['/M', 'OpId has no package before the service'],
    ['a.v1./M', 'OpId has no service before `/`'],
    ['a.v1.S./M', 'OpId has no service before `/`'],
    ['a.v1.1S/M', 'OpId service `1S` is not a protobuf identifier'],
    ['a.v1.S é/M', 'OpId service `S é` is not a protobuf identifier'],
    ['a.v1.Sé/M', 'OpId service `Sé` is not a protobuf identifier'],
    ['a.v1.S/M/N', 'OpId method `M/N` is not a protobuf identifier'],
    ['a.v1.S/1M', 'OpId method `1M` is not a protobuf identifier'],
    ['a.v1.S/M-N', 'OpId method `M-N` is not a protobuf identifier'],
    [
      'a.b.S/M',
      'OpId package is invalid: contract package must end with a major version segment such as `v1` or `v2beta1`, found `b`',
    ],
    [
      'a..v1.S/M',
      'OpId package is invalid: contract package segment `` is not a protobuf identifier',
    ],
    [
      'a.b-c.v1.S/M',
      'OpId package is invalid: contract package segment `b-c` is not a protobuf identifier',
    ],
    [
      'a.v1.v0.S/M',
      'OpId package is invalid: contract package must end with a major version segment such as `v1` or `v2beta1`, found `v0`',
    ],
  ])('is no op id: %j, which Rust refuses as "%s"', (text, why) => {
    expect(readOpId(text)).toEqual({ ok: false, why });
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
