import { describe, expect, it } from 'vitest';

import { reasonOf } from './completion-result.js';

describe('what a decoder that failed said', () => {
  it('is the message of an error, and the text of anything else it threw', () => {
    expect(reasonOf(new Error('truncated'))).toBe('truncated');
    expect(reasonOf('truncated')).toBe('truncated');
    expect(reasonOf(7)).toBe('7');
  });
});
