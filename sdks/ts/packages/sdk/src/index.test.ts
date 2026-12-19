import { describe, expect, it } from 'vitest';

import { SDK_NAME } from './index.js';

describe('the identity of the runtime', () => {
  it('names itself ostrel-ts on the wire', () => {
    expect(SDK_NAME).toBe('ostrel-ts');
  });
});
