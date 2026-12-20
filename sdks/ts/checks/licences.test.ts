// The licence check against listings it is given: what it refuses, what it permits, and that it refuses a listing
// it found nothing in. A check that passes when it examined nothing cannot be told from one that examined
// everything and found it clean.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

import { describe, expect, it } from 'vitest';

const script = resolve(import.meta.dirname, '../scripts/check-licenses.mjs');

type Run = { readonly status: number; readonly output: string };

function checking(listing: unknown): Run {
  const file = join(mkdtempSync(join(tmpdir(), 'licences-')), 'listing.json');
  writeFileSync(file, JSON.stringify(listing));
  try {
    return {
      status: 0,
      output: execFileSync('node', [script, file], { encoding: 'utf8', stdio: 'pipe' }),
    };
  } catch (error) {
    const failure = error as { status: number; stdout: string; stderr: string };
    return { status: failure.status, output: `${failure.stdout}${failure.stderr}` };
  }
}

const dependency = (version: string, license: string) => ({ version, license });

describe('the licence check', () => {
  it('permits a listing whose every package carries a licence of the policy, and says how many it read', () => {
    const run = checking({
      dependencies: {
        '@bufbuild/protobuf': dependency('2.2.0', 'Apache-2.0'),
        tslib: dependency('2.6.0', 'BSD-3-Clause'),
      },
    });
    expect(run).toEqual({ status: 0, output: expect.stringContaining('2 shipped packages') });
  });

  it('refuses a package whose licence the policy does not permit, naming it', () => {
    const run = checking({ dependencies: { copyleft: dependency('1.0.0', 'GPL-3.0') } });
    expect(run.status).toBe(1);
    expect(run.output).toContain('copyleft@1.0.0 is licensed GPL-3.0');
  });

  it('refuses a listing it found no package in, rather than reporting it clean', () => {
    expect(checking({ dependencies: {} })).toEqual({
      status: 1,
      output: expect.stringContaining('no shipped package'),
    });
  });

  it('refuses a listing that holds no dependencies at all', () => {
    expect(checking({}).status).toBe(1);
  });
});
