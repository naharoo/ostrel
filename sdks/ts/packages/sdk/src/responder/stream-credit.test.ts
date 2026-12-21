import { describe, expect, it } from 'vitest';

import { Credit } from './stream-credit.js';

describe('the credit a caller grants the channel up', () => {
  it('lets an item go when the grant covers its count and its bytes, and uses both', () => {
    const credit = new Credit(2, 10);
    expect(credit.tryTake(4)).toBe(true);
    expect(credit.tryTake(6)).toBe(true);
    expect(credit.tryTake(0)).toBe(false);
  });

  it('refuses an item the bytes do not cover and leaves the credit as it was', () => {
    const credit = new Credit(5, 3);
    expect(credit.tryTake(4)).toBe(false);
    expect(credit.tryTake(3)).toBe(true);
  });

  it('refuses an item when no count is left, whatever the bytes', () => {
    expect(new Credit(0, 1_000).tryTake(1)).toBe(false);
  });

  it('adds what the node grants later', () => {
    const credit = new Credit(0, 0);
    credit.add(1, 5);
    expect(credit.tryTake(5)).toBe(true);
    expect(credit.tryTake(0)).toBe(false);
  });
});
