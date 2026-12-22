import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import {
  SDK_VERSION,
  admission,
  requireRuntime,
  type Admission,
  type RuntimeAdmits,
} from './runtime.js';

const HERE = dirname(fileURLToPath(import.meta.url));

interface Vector {
  readonly required: string;
  readonly runtime: string;
  readonly expected: Admission;
}

const vectors = (
  JSON.parse(
    readFileSync(join(HERE, '../../../../conformance/vectors/runtime-range.json'), 'utf8'),
  ) as { cases: Vector[] }
).cases;

describe('the range of runtimes a stub names', () => {
  it('has the 85 vectors the conformance suite pins', () => {
    expect(vectors).toHaveLength(85);
  });

  it.each(vectors.map((vector) => [vector.required, vector.runtime, vector.expected] as const))(
    'admits %j of %j as %s',
    (required, runtime, expected) => {
      expect(admission(required, runtime)).toBe(expected);
    },
  );
});

describe('the runtime the sdk is', () => {
  it('has the version of its package', () => {
    const manifest = JSON.parse(readFileSync(join(HERE, '../package.json'), 'utf8')) as {
      version: string;
    };
    expect(SDK_VERSION).toBe(manifest.version);
  });

  it('admits the range a stub of its own version names', () => {
    expect(() => {
      requireRuntime(`^${SDK_VERSION}`);
    }).not.toThrow();
  });

  it('refuses a stub generated for another runtime', () => {
    expect(() => {
      requireRuntime('^99.0.0');
    }).toThrow(
      new Error(
        `the generated code needs another version of @naharoo/ostrel-sdk than the ${SDK_VERSION} linked: it names ^99.0.0`,
      ),
    );
  });

  it('refuses a stub that names no range', () => {
    expect(() => {
      requireRuntime('0.1.0');
    }).toThrow(
      new Error(
        'the generated code declares no runtime range of the form ^MAJOR.MINOR.PATCH[-PRE]: it names 0.1.0',
      ),
    );
  });

  it('refuses to be linked with no version', () => {
    expect(() => {
      requireRuntime('^0.1.0', 'latest');
    }).toThrow(new Error('the linked @naharoo/ostrel-sdk has no version'));
  });

  it('is told at the type level whether a range is admitted', () => {
    const admitted: RuntimeAdmits<`^${typeof SDK_VERSION}`> = true;
    // @ts-expect-error a range of another runtime admits nothing
    const refused: RuntimeAdmits<'^99.0.0'> = true;
    expect([admitted, refused]).toEqual([true, true]);
  });
});
