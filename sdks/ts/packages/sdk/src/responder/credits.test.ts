import { describe, expect, it } from 'vitest';

import { CapacityError, Credits, CreditsError, capacityOf } from './credits.js';

describe('a capacity', () => {
  it.each([1, 8, 4_294_967_295])('is %i invocations', (capacity) => {
    expect(capacityOf(capacity)).toBe(capacity);
  });

  it('is never zero', () => {
    expect(() => capacityOf(0)).toThrow(
      new CapacityError('a capacity of zero serves no invocation'),
    );
  });

  it.each([-1, 1.5, Number.NaN, 4_294_967_296, Number.POSITIVE_INFINITY])(
    'is refused as %s',
    (capacity) => {
      expect(() => capacityOf(capacity)).toThrow(
        new CapacityError(
          `a capacity is a whole number of invocations from 1 to 4294967295, not ${String(capacity)}`,
        ),
      );
    },
  );
});

describe('the credits of a registration', () => {
  it('grant what the capacity leaves free, and nothing more until the node uses some', () => {
    const credits = new Credits(4);
    expect(credits.nextGrant(0)).toBe(4);
    expect(credits.nextGrant(0)).toBeUndefined();
    credits.invoked();
    expect(credits.nextGrant(1)).toBeUndefined();
    expect(credits.nextGrant(0)).toBe(1);
  });

  it('count the attempts in flight against the capacity', () => {
    const credits = new Credits(4);
    expect(credits.nextGrant(3)).toBe(1);
    expect(credits.nextGrant(4)).toBeUndefined();
  });

  it('never grant below nothing when more are in flight than the capacity', () => {
    expect(new Credits(2).nextGrant(5)).toBeUndefined();
  });

  it('refuse an invocation no credit was granted for', () => {
    expect(() => {
      new Credits(2).invoked();
    }).toThrow(new CreditsError());
    expect(new CreditsError().message).toBe(
      'the node sent an invocation the responder granted no credit for',
    );
  });

  it('are held by one node only: a new session starts with none held', () => {
    const credits = new Credits(3);
    credits.nextGrant(0);
    credits.newSession();
    expect(() => {
      credits.invoked();
    }).toThrow(CreditsError);
    expect(credits.nextGrant(0)).toBe(3);
  });
});
