import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import { CONTENT_HASH, DESCRIPTOR_SET } from './contract.js';

const golden = readFileSync(
  join(
    import.meta.dirname,
    '../../../../crates/ostrel-codegen/tests/golden/ts/acme/orders/v1/orders_ostrel.ts',
  ),
  'utf8',
);

describe('the contract the responder of the driver serves', () => {
  it('has the content hash its golden stub carries', () => {
    expect(golden).toContain(`export const CONTENT_HASH = "${CONTENT_HASH}";`);
  });

  it('has the descriptor set its golden stub carries, line for line', () => {
    const base64 = Buffer.from(DESCRIPTOR_SET).toString('base64');
    const written = [...golden.matchAll(/^\s+"([A-Za-z0-9+/=]+)",$/gm)]
      .map((match) => match[1])
      .join('');
    expect(base64).toBe(written);
  });
});
