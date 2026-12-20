import { create } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';

import { durationOfMs, msOfDuration } from './duration.js';

describe('a duration of milliseconds', () => {
  it.each([
    [1_000, 1n, 0],
    [2_500.5, 2n, 500_500_000],
    [0.000001, 0n, 1],
    [1_999.9999999, 2n, 0],
    [315_576_000_000_000, 315_576_000_000n, 0],
  ])('is %s ms as %s s and %s ns', (ms, seconds, nanos) => {
    expect(durationOfMs(ms)).toEqual(create(DurationSchema, { seconds, nanos }));
  });

  it('reads back as the milliseconds it was made of', () => {
    expect(msOfDuration(durationOfMs(2_500.5))).toBe(2_500.5);
    expect(msOfDuration(undefined)).toBeUndefined();
  });
});
