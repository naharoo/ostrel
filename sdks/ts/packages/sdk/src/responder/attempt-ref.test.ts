import { describe, expect, it } from 'vitest';

import { attemptKey, compareAttempts, type AttemptRef } from './attempt-ref.js';

const ref = (callId: string, branch: string, attempt: number): AttemptRef => ({
  callId,
  branch,
  attempt,
});

describe('the order of attempts', () => {
  it.each([
    ['a call id that sorts before', ref('c_1', '', 1), ref('c_2', '', 1), -1],
    ['a call id that sorts after', ref('c_2', '', 1), ref('c_1', '', 1), 1],
    ['a branch that sorts before', ref('c_1', 'a', 1), ref('c_1', 'b', 1), -1],
    ['a branch that sorts after', ref('c_1', 'b', 1), ref('c_1', 'a', 1), 1],
    ['an attempt number that is lower', ref('c_1', 'a', 1), ref('c_1', 'a', 3), -2],
    ['an attempt number that is higher', ref('c_1', 'a', 3), ref('c_1', 'a', 1), 2],
    ['the same attempt', ref('c_1', 'a', 1), ref('c_1', 'a', 1), 0],
  ])(
    'puts %s first or last by the call id, then the branch, then the number',
    (_why, left, right, order) => {
      expect(compareAttempts(left, right)).toBe(order);
    },
  );

  it('names an attempt by its call, branch and number, so that two attempts of one call differ', () => {
    expect(attemptKey(ref('c_1', 'a', 1))).not.toBe(attemptKey(ref('c_1', 'a', 2)));
    expect(attemptKey(ref('c_1', 'a', 1))).toBe(attemptKey(ref('c_1', 'a', 1)));
  });
});
