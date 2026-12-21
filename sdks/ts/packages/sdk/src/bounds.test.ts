import { describe, expect, it } from 'vitest';

import { Bounds, BoundsError } from './bounds.js';

describe('the default bounds', () => {
  it('are what the protocol of a client has always used', () => {
    expect(Bounds.DEFAULT).toEqual({
      connectMs: 10_000,
      attemptMs: 10_000,
      sessionOpenStartMs: 2_000,
      sessionOpenCapMs: 10_000,
      maxDecodingMessageBytes: 32 * 1024 * 1024,
    });
  });

  it('hold', () => {
    expect(() => {
      Bounds.check(Bounds.DEFAULT);
    }).not.toThrow();
  });
});

describe('bounds that cannot hold', () => {
  it.each([
    ['connect', { connectMs: 0 }],
    ['attempt', { attemptMs: 0 }],
    ['session opening start', { sessionOpenStartMs: 0 }],
    ['session opening cap', { sessionOpenCapMs: 0 }],
    ['decoding limit', { maxDecodingMessageBytes: 0 }],
  ])('are refused when the %s bound is nothing', (bound, change) => {
    expect(() => {
      Bounds.check({ ...Bounds.DEFAULT, ...change });
    }).toThrow(
      new BoundsError(`the ${bound} bound is nothing: a client would give up before it began`),
    );
  });

  it('are refused when the first Session attempt waits longer than the cap', () => {
    expect(() => {
      Bounds.check({ ...Bounds.DEFAULT, sessionOpenStartMs: 11_000, sessionOpenCapMs: 10_000 });
    }).toThrow(
      new BoundsError(
        'the first attempt to open a Session may wait 11000 ms, longer than the 10000 ms no attempt waits more than',
      ),
    );
  });

  it('hold when the first Session attempt waits exactly the cap', () => {
    expect(() => {
      Bounds.check({ ...Bounds.DEFAULT, sessionOpenStartMs: 10_000, sessionOpenCapMs: 10_000 });
    }).not.toThrow();
  });

  it('name the first bound that is nothing', () => {
    expect(() => {
      Bounds.check({ ...Bounds.DEFAULT, connectMs: 0, attemptMs: 0 });
    }).toThrow(/the connect bound/);
  });
});
