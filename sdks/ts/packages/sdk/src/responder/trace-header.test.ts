import { describe, expect, it } from 'vitest';

import { decodeBaggage, parseTraceparent, parseTraceState } from './trace-header.js';

const TRACE = '0af7651916cd43dd8448eb211c80319c';
const SPAN = 'b7ad6b7169203331';

describe('a traceparent', () => {
  it.each([
    ['00', 0],
    ['01', 1],
    ['fe', 0xfe],
    ['ff', 0xff],
  ])('is read as the ids and the flags %s of version 00', (flags, number) => {
    expect(parseTraceparent(`00-${TRACE}-${SPAN}-${flags}`)).toEqual({
      traceId: TRACE,
      spanId: SPAN,
      flags: number,
    });
  });

  it.each([
    ['is empty', ''],
    ['is no traceparent', 'nonsense'],
    ['is of a version after 00', `01-${TRACE}-${SPAN}-01`],
    ['is of the version ff', `ff-${TRACE}-${SPAN}-01`],
    ['is of a version in upper case', `0A-${TRACE}-${SPAN}-01`],
    ['has no flags', `00-${TRACE}-${SPAN}`],
    ['has no span id', `00-${TRACE}`],
    ['has a fifth field', `00-${TRACE}-${SPAN}-01-extra`],
    ['ends in a dash', `00-${TRACE}-${SPAN}-01-`],
    ['has a trace id of 31 digits', `00-${TRACE.slice(1)}-${SPAN}-01`],
    ['has a trace id of 33 digits', `00-${TRACE}0-${SPAN}-01`],
    ['has a span id of 15 digits', `00-${TRACE}-${SPAN.slice(1)}-01`],
    ['has a span id of 17 digits', `00-${TRACE}-${SPAN}0-01`],
    ['has flags of one digit', `00-${TRACE}-${SPAN}-1`],
    ['has flags of three digits', `00-${TRACE}-${SPAN}-001`],
    ['has a trace id in upper case', `00-${TRACE.toUpperCase()}-${SPAN}-01`],
    ['has a span id in upper case', `00-${TRACE}-${SPAN.toUpperCase()}-01`],
    ['has flags in upper case', `00-${TRACE}-${SPAN}-0A`],
    ['has a trace id that is not hex', `00-${TRACE.slice(1)}g-${SPAN}-01`],
    ['has flags that are not hex', `00-${TRACE}-${SPAN}-0x`],
    ['has a trace id of all zeros', `00-${'0'.repeat(32)}-${SPAN}-01`],
    ['has a span id of all zeros', `00-${TRACE}-${'0'.repeat(16)}-01`],
    ['has a space around it', ` 00-${TRACE}-${SPAN}-01`],
    ['has a line break after it', `00-${TRACE}-${SPAN}-01\n`],
  ])('is none where it %s', (_why, text) => {
    expect(parseTraceparent(text)).toBeUndefined();
  });
});

describe('a tracestate', () => {
  it('is kept as the members it names, in their order', () => {
    expect(parseTraceState('a=1,b=2')?.serialize()).toBe('a=1,b=2');
  });

  it('is empty where it is empty', () => {
    expect(parseTraceState('')?.serialize()).toBe('');
  });

  it('keeps the vendor of a key and the value as it is written', () => {
    expect(parseTraceState('tenant@vendor=x y')?.serialize()).toBe('tenant@vendor=x y');
  });

  it('drops the blanks around a member and the members that are empty', () => {
    expect(parseTraceState(' a=1 ,\tb=2\t,, ,')?.serialize()).toBe('a=1,b=2');
  });

  it('reads a value that begins with equal signs without them, as the Rust runtime does', () => {
    expect(parseTraceState('a==x')?.serialize()).toBe('a=x');
  });

  it('is read by name, and has no member of another name', () => {
    const state = parseTraceState('a=1,b=2');
    expect(state?.get('b')).toBe('2');
    expect(state?.get('c')).toBeUndefined();
  });

  it('is changed into a new one, the member set first and the member unset gone', () => {
    const state = parseTraceState('a=1,b=2');
    expect(state?.set('c', '3').serialize()).toBe('c=3,a=1,b=2');
    expect(state?.set('b', '9').serialize()).toBe('b=9,a=1');
    expect(state?.unset('a').serialize()).toBe('b=2');
    expect(state?.serialize()).toBe('a=1,b=2');
  });

  it('keeps a member with an empty key, as the Rust runtime does', () => {
    expect(parseTraceState('=1')?.serialize()).toBe('=1');
  });

  it('is not changed by a member whose key or value is not one', () => {
    const state = parseTraceState('a=1');
    expect(state?.set('A', '1').serialize()).toBe('a=1');
    expect(state?.set('b', 'x,y').serialize()).toBe('a=1');
    expect(state?.unset('A').serialize()).toBe('a=1');
  });

  it('keeps 32 members where one is set, and drops the last', () => {
    const members = Array.from({ length: 32 }, (_unused, index) => `k${String(index)}=v`);
    const set = parseTraceState(members.join(','))?.set('new', '1').serialize();
    expect(set).toBe(['new=1', ...members.slice(0, 31)].join(','));
  });

  it('keeps 32 members and does not read the ones after, which may be anything', () => {
    const members = Array.from({ length: 32 }, (_unused, index) => `k${String(index)}=v`);
    expect(parseTraceState([...members, 'not a member'].join(','))?.serialize()).toBe(
      members.join(','),
    );
  });

  it.each([
    ['has a member without an equal sign, though the others are good', 'a=1,b'],
    ['has only a member without an equal sign', 'b'],
    ['has a key in upper case', 'A=1'],
    ['has a key that begins with an underscore', '_a=1'],
    ['has a key with two vendors', 'a@b@c=1'],
    ['has a key with a vendor of more than 13 characters', `a@${'b'.repeat(14)}=1`],
    ['has a key of more than 256 characters', `${'a'.repeat(257)}=1`],
    ['has a value of more than 256 characters', `a=${'b'.repeat(257)}`],
    ['has a value with an equal sign', 'a=b=c'],
  ])('is empty as a whole, and no part of it kept, where it %s', (_why, text) => {
    expect(parseTraceState(text)).toBeUndefined();
  });
});

describe('a tracestate, read as the Rust runtime reads it', () => {
  // The comma rule of a value is unreachable through the parser, which splits at commas first: `k=a,b` fails as a piece
  // with no equal sign. The equal sign rule is reachable only after the leading ones are stripped (`a==b=c`).
  const good = (count: number, from = 0): string[] =>
    Array.from({ length: count }, (_unused, index) => `k${String(from + index)}=v`);

  it('counts every piece of the first 32, the empty ones too, before it skips the empty ones', () => {
    expect(parseTraceState(`${','.repeat(31)}a=1,b=2`)?.serialize()).toBe('a=1');
  });

  it('drops the pieces after the 32nd without reading them, so that an invalid member at the 33rd has no effect', () => {
    const pieces = [...good(32), 'not a member'];
    expect(parseTraceState(pieces.join(','))?.serialize()).toBe(good(32).join(','));
  });

  it('is empty as a whole where an invalid member is the 32nd piece', () => {
    expect(parseTraceState([...good(31), 'not a member'].join(','))).toBeUndefined();
  });

  it('counts 20 empty pieces among the 32, and is empty as a whole with a bad one as the 32nd', () => {
    const pieces = [...Array.from({ length: 20 }, () => ''), ...good(11), 'bad'];
    expect(pieces).toHaveLength(32);
    expect(parseTraceState(pieces.join(','))).toBeUndefined();
  });

  it('counts 20 empty pieces among the 32, and ignores a bad one as the 33rd', () => {
    const pieces = [...Array.from({ length: 20 }, () => ''), ...good(12), 'bad'];
    expect(parseTraceState(pieces.join(','))?.serialize()).toBe(good(12).join(','));
  });

  it('ignores a trailing comma', () => {
    expect(parseTraceState('a=1,')?.serialize()).toBe('a=1');
  });

  it('trims a piece of spaces and tabs', () => {
    expect(parseTraceState('\t a=1 \t')?.serialize()).toBe('a=1');
    expect(parseTraceState(' a=1')?.serialize()).toBe('a=1');
  });

  const BLANKS = [
    ['a no-break space U+00A0', '\u00a0'],
    ['an em space U+2003', '\u2003'],
    ['a vertical tab U+000B', '\v'],
    ['a form feed U+000C', '\f'],
    ['a carriage return U+000D', '\r'],
    ['a line feed U+000A', '\n'],
  ] as const;

  it.each(BLANKS)(
    'a blank other than space and tab before a member lands in its key, which it makes invalid: %s',
    (_name, blank) => {
      expect(parseTraceState(`${blank}a=1`)).toBeUndefined();
    },
  );

  it.each(BLANKS)(
    'one after a member stays in the value, which has no character check: %s',
    (_name, blank) => {
      expect(parseTraceState(`a=1${blank}`)?.serialize()).toBe(`a=1${blank}`);
    },
  );

  it('is empty as a whole where a piece has no equal sign, though the others are good', () => {
    expect(parseTraceState('a=1,b,c=3')).toBeUndefined();
  });

  it('does not trim the key any further, so that a key with a blank before the equal sign is no key', () => {
    expect(parseTraceState('a =1')).toBeUndefined();
  });

  it('keeps an empty value, and strips every equal sign a value begins with', () => {
    expect(parseTraceState('a=')?.serialize()).toBe('a=');
    expect(parseTraceState('a==b')?.serialize()).toBe('a=b');
    expect(parseTraceState('a=====b')?.serialize()).toBe('a=b');
  });

  it('refuses an equal sign inside a value, after those it begins with', () => {
    expect(parseTraceState('a==b=c')).toBeUndefined();
  });

  it('takes the empty key for a valid one', () => {
    expect(parseTraceState('=1')?.serialize()).toBe('=1');
  });

  it.each([
    ['of 256 bytes', 'a'.repeat(256), true],
    ['of 257 bytes', 'a'.repeat(257), false],
    ['of lower-case letters, digits, underscore, dash, asterisk and slash', 'a0_-*/', true],
    ['that begins with a digit', '0a', true],
    ['that begins with a dash', '-a', false],
    ['that begins with an asterisk', '*a', false],
    ['that begins with a slash', '/a', false],
    ['that begins with an at sign', '@a', false],
    ['with an upper-case letter', 'aB', false],
    ['with a dot', 'a.b', false],
    ['with a space', 'a b', false],
    ['with a character that is not ASCII', 'a\u00e9', false],
    ['with a vendor of 13 bytes', `a@${'b'.repeat(13)}`, true],
    ['with a vendor of 14 bytes', `a@${'b'.repeat(14)}`, false],
    ['with a vendor that begins with a digit', 'a@0b', true],
    ['with a vendor that begins with an underscore', 'a@_b', false],
    ['with a vendor that begins with a dash', 'a@-b', false],
    [
      'with a vendor that holds underscore, dash, asterisk and slash after its first character',
      'a@b_-*/',
      true,
    ],
    ['with an at sign and nothing after it', 'a@', true],
    ['with two at signs', 'a@b@c', false],
    [
      'with a long tenant before a vendor of 13 bytes',
      `${'a'.repeat(200)}@${'b'.repeat(13)}`,
      true,
    ],
  ])('takes a key %s for %s', (_why, key, valid) => {
    expect(parseTraceState(`${key}=1`)?.serialize()).toBe(valid ? `${key}=1` : undefined);
  });

  it.each([
    ['of 256 bytes', 'a'.repeat(256), true],
    ['of 257 bytes', 'a'.repeat(257), false],
    ['of 128 characters of two bytes each', '\u00e9'.repeat(128), true],
    ['of 128 characters of two bytes each and one more byte', `${'\u00e9'.repeat(128)}a`, false],
    ['with spaces inside', 'a b  c', true],
    ['with a character that is not ASCII', '\u00fcn\u00ef', true],
    ['with a quote and a semicolon', '"x";y', true],
    ['of 512 bytes, which is 256 characters of two bytes each', '\u00e9'.repeat(256), false],
  ])('takes a value %s for %s', (_why, value, valid) => {
    const text = `k=${value}`;
    expect(parseTraceState(text)?.serialize()).toBe(valid ? text : undefined);
  });

  it('keeps two members of one key, both, in their order', () => {
    expect(parseTraceState('a=1,b=2,a=3')?.serialize()).toBe('a=1,b=2,a=3');
  });

  it('reads the first of two members of one key', () => {
    expect(parseTraceState('a=1,a=3')?.get('a')).toBe('1');
  });
});

describe('a baggage', () => {
  it('is read as the members it names, in their order, with their properties', () => {
    expect(decodeBaggage('a=1;x=y,b=2,c=3;p;q=r')).toEqual([
      ['a', '1', 'x=y'],
      ['b', '2', ''],
      ['c', '3', 'p;q=r'],
    ]);
  });

  it('is empty where it is empty', () => {
    expect(decodeBaggage('')).toEqual([]);
  });

  it('splits a member at its first equal sign, so that the rest is the value', () => {
    expect(decodeBaggage('a=b=c')).toEqual([['a', 'b=c', '']]);
  });

  it('takes an empty value for a member', () => {
    expect(decodeBaggage('a=')).toEqual([['a', '', '']]);
  });

  it('trims the key, the value and the properties', () => {
    expect(decodeBaggage(' a = 1 ; p = q ')).toEqual([['a', '1', 'p = q']]);
  });

  it('decodes a value written in percent encoding, in lower or upper case, and keeps a plus sign', () => {
    expect(decodeBaggage('a=ana%2fmaria%2F%C3%A9+b')).toEqual([['a', 'ana/maria/\u00e9+b', '']]);
  });

  it('keeps a character that is not ASCII, as it is written', () => {
    expect(decodeBaggage('a=\u00e9')).toEqual([['a', '\u00e9', '']]);
  });

  it('never decodes a key', () => {
    expect(decodeBaggage('b%20c=2')).toEqual([['b%20c', '2', '']]);
  });

  it('keeps the whole alphabet of a token in a key', () => {
    expect(decodeBaggage("aZ09!#$%&'*+-.^_`|~=v")).toEqual([["aZ09!#$%&'*+-.^_`|~", 'v', '']]);
  });

  it.each([
    ['has no equal sign', 'not a member'],
    ['has an empty key', '=1'],
    ['has a key that is only blanks', '  =1'],
    ['has a space in its key', 'b c=1'],
    ['has a key with a parenthesis', 'a(b)=1'],
    ['has a key with a slash', 'a/b=1'],
    ['has a key with a colon', 'a:b=1'],
    ['has a key with a quote', 'a"b=1'],
    ['has a key with an at sign', 'a@b=1'],
    ['has a percent sign that ends the value', 'a=%'],
    ['has one digit after a percent sign', 'a=%4'],
    ['has a percent sign that no hex digits follow', 'a=%zz'],
    ['has one hex digit and one that is not', 'a=%4g'],
    ['has a percent sign before a character that is not ASCII', 'a=%\u00e91'],
    ['has a value that is not UTF-8 once decoded', 'a=%ff'],
    ['has a value of a UTF-8 sequence that is cut', 'a=%C3'],
    ['has a value of an overlong UTF-8 sequence', 'a=%C0%80'],
  ])('drops the member that %s, and only it', (_why, member) => {
    expect(decodeBaggage(`first=1,${member},last=3`)).toEqual([
      ['first', '1', ''],
      ['last', '3', ''],
    ]);
  });

  it('keeps a byte order mark that a value starts with', () => {
    expect(decodeBaggage('a=%EF%BB%BFx')).toEqual([['a', '\u{feff}x', '']]);
  });
});
