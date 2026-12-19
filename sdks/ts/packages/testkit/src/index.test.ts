import { describe, expect, it } from 'vitest';

import { sdkName } from './index.js';

describe('the wiring of the test kit', () => {
  it('sees the runtime it is built on', () => {
    expect(sdkName()).toBe('ostrel-ts');
  });
});
