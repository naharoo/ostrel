import { describe, expect, it } from 'vitest';

import * as kit from './index.js';

describe('the surface of the test kit', () => {
  it('is the node a test starts, where it takes it from, and what it refuses', () => {
    expect(Object.keys(kit).sort()).toEqual(
      [
        'ContractRefused',
        'NodeSourceError',
        'NodeStartError',
        'OstrelNode',
        'TestkitSeamError',
        'pushContract',
        'resolveNodeSource',
      ].sort(),
    );
  });
});
