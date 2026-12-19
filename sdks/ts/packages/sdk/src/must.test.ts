import { describe, expect, it } from 'vitest';

import { must } from './must.js';

const isRange = (error: unknown): error is RangeError => error instanceof RangeError;

describe('an error that is expected', () => {
  it('is the error where it is the kind expected', () => {
    const error = new RangeError('x');
    expect(must(error, isRange)).toBe(error);
  });

  it('is thrown on, as it is, where it is another kind', () => {
    const error = new TypeError('a bug');
    expect(() => must(error, isRange)).toThrow(error);
  });
});
