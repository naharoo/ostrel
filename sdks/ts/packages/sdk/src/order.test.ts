import { describe, expect, it } from 'vitest';

import { compareOpIds, compareUtf8, sortedOps, sortedUtf8 } from './order.js';

const lessThan = (left: string, right: string): boolean => left < right;

describe('the order of strings as Rust orders them, which is by the bytes of their UTF-8', () => {
  it('orders a string below one it is a prefix of', () => {
    expect(compareUtf8('a', 'ab')).toBeLessThan(0);
    expect(compareUtf8('ab', 'a')).toBeGreaterThan(0);
    expect(compareUtf8('ab', 'ab')).toBe(0);
  });

  it('orders by byte where a UTF-16 code unit would order the other way', () => {
    // U+FF04 is one code unit 0xFF04 and the bytes EF BC 84; U+1F600 is the code units D83D DE00 and the bytes F0 9F 98 80.
    // By code unit the pair is first (D83D < FF04), by byte it is last (F0 > EF).
    const wide = '\u{FF04}';
    const pair = '\u{1F600}';
    expect(lessThan(wide, pair)).toBe(false);
    expect(compareUtf8(wide, pair)).toBeLessThan(0);
    expect(compareUtf8(pair, wide)).toBeGreaterThan(0);
  });

  it('orders three strings that are neither sorted nor reversed, exactly', () => {
    expect(sortedUtf8(['\u{1F600}', 'b', '\u{FF04}', 'a', 'ab'])).toEqual([
      'a',
      'ab',
      'b',
      '\u{FF04}',
      '\u{1F600}',
    ]);
  });

  it('leaves the list it was given as it was', () => {
    const given = ['b', 'a', 'c'];
    sortedUtf8(given);
    expect(given).toEqual(['b', 'a', 'c']);
  });
});

describe('the order of op ids as Rust orders them, by package, then service, then method', () => {
  it('orders a service below one it is a prefix of, and a method likewise', () => {
    expect(sortedOps(['a.b.v1.Svc2/M', 'a.b.v1.Svc/N', 'a.b.v1.Svc/M', 'a.b.v1.Svc/MM'])).toEqual([
      'a.b.v1.Svc/M',
      'a.b.v1.Svc/MM',
      'a.b.v1.Svc/N',
      'a.b.v1.Svc2/M',
    ]);
  });

  it('orders by the whole package before the service, which the text of the op id does not', () => {
    // `a.v1.zed/M` is service `zed` of package `a.v1`, and `a.v1.sub.v1.Svc/M` is service `Svc` of package `a.v1.sub.v1`. A
    // package is below one it is a prefix of, so the first is below the second; as texts `z` is above `s`, the other way.
    expect(lessThan('a.v1.zed/M', 'a.v1.sub.v1.Svc/M')).toBe(false);
    expect(compareOpIds('a.v1.zed/M', 'a.v1.sub.v1.Svc/M')).toBeLessThan(0);
    expect(compareOpIds('a.v1.sub.v1.Svc/M', 'a.v1.zed/M')).toBeGreaterThan(0);
    expect(
      sortedOps(['a.v1.zed.v1.Svc/M', 'a.v1.sub.v1.Svc/M', 'a.v1.Svc/M', 'a.v1.zed/M']),
    ).toEqual(['a.v1.Svc/M', 'a.v1.zed/M', 'a.v1.sub.v1.Svc/M', 'a.v1.zed.v1.Svc/M']);
  });

  it('orders packages where one is a prefix of another by the shorter first', () => {
    expect(sortedOps(['a.bc.v1.S/M', 'a.b.v1.S/M', 'a.b.v1.T/M', 'a.b0.v1.S/M'])).toEqual([
      'a.b.v1.S/M',
      'a.b.v1.T/M',
      'a.b0.v1.S/M',
      'a.bc.v1.S/M',
    ]);
  });

  it('orders three ops that are neither sorted nor reversed, exactly', () => {
    expect(
      sortedOps([
        'acme.orders.v1.Orders/Create',
        'acme.keys.v1.Keys/Get',
        'acme.orders.v1.Orders/Amend',
      ]),
    ).toEqual([
      'acme.keys.v1.Keys/Get',
      'acme.orders.v1.Orders/Amend',
      'acme.orders.v1.Orders/Create',
    ]);
  });

  it('is equal for the same op, and below for a package below', () => {
    expect(compareOpIds('a.v1.S/M', 'a.v1.S/M')).toBe(0);
    expect(compareOpIds('a.v1.S/M', 'a.v2.S/M')).toBeLessThan(0);
  });

  it.each([
    ['', 'OpId is empty'],
    ['a.v1.S', 'OpId must separate the service from the method with `/`'],
    [
      'a.b.S/M',
      'OpId package is invalid: contract package must end with a major version segment such as `v1` or `v2beta1`, found `b`',
    ],
    ['a.v1.S/M/N', 'OpId method `M/N` is not a protobuf identifier'],
  ])('refuses `%s` as no op id, with what Rust says of it', (text, why) => {
    const refused = new RangeError(`\`${text}\` is no op id: ${why}`);
    expect(() => compareOpIds(text, 'a.v1.S/M')).toThrow(refused);
    expect(() => compareOpIds('a.v1.S/M', text)).toThrow(refused);
    expect(() => sortedOps([text, 'a.v1.S/M'])).toThrow(refused);
  });
});
