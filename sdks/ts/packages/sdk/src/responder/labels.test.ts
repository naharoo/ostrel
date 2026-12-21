import { describe, expect, it } from 'vitest';

import {
  InstanceLabelsError,
  MAX_INSTANCE_LABELS,
  MAX_INSTANCE_LABEL_BYTES,
  instanceLabels,
} from './labels.js';

function labelsOf(count: number): [string, string][] {
  return Array.from({ length: count }, (_, at): [string, string] => [`l${String(at)}`, '']);
}

describe('the labels of a responder instance', () => {
  it('are the pairs it declared', () => {
    expect(
      instanceLabels([
        ['zone', 'eu'],
        ['pod', 'a'],
      ]),
    ).toEqual(
      new Map([
        ['zone', 'eu'],
        ['pod', 'a'],
      ]),
    );
  });

  it('may be none, and may fill the allowance exactly', () => {
    expect(instanceLabels([]).size).toBe(0);
    expect(instanceLabels(labelsOf(MAX_INSTANCE_LABELS)).size).toBe(MAX_INSTANCE_LABELS);
    expect(instanceLabels([['k', 'v'.repeat(MAX_INSTANCE_LABEL_BYTES - 1)]]).size).toBe(1);
  });

  it('are refused when there are more than the node allows', () => {
    expect(() => instanceLabels(labelsOf(MAX_INSTANCE_LABELS + 1))).toThrow(
      new InstanceLabelsError('a responder instance declares 17 labels, more than the 16 allowed'),
    );
  });

  it('are refused when one has no name', () => {
    expect(() => instanceLabels([['', 'x']])).toThrow(
      new InstanceLabelsError('an instance label has no name'),
    );
  });

  it('are refused when a name and its value together are over the bound, counted in bytes', () => {
    expect(() => instanceLabels([['k', 'v'.repeat(MAX_INSTANCE_LABEL_BYTES)]])).toThrow(
      new InstanceLabelsError(
        'the instance label `k` is 257 bytes long, longer than the 256 allowed',
      ),
    );
    expect(() => instanceLabels([['é', 'é'.repeat(128)]])).toThrow(
      new InstanceLabelsError(
        'the instance label `é` is 258 bytes long, longer than the 256 allowed',
      ),
    );
  });

  it('are refused when a name is declared twice', () => {
    expect(() =>
      instanceLabels([
        ['zone', 'a'],
        ['zone', 'b'],
      ]),
    ).toThrow(new InstanceLabelsError('the instance label `zone` is declared twice'));
  });
});
