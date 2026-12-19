import { describe, expect, it } from 'vitest';

import { NodeSourceError, resolveNodeSource } from './node-source.js';

describe('where a test kit takes its node from', () => {
  it('is the local binary OSTREL_BIN names, before anything else', () => {
    expect(
      resolveNodeSource({ OSTREL_BIN: '/usr/bin/ostrel', OSTREL_IMAGE: 'ostrel:dev' }, '0.1.0'),
    ).toEqual({ kind: 'binary', path: '/usr/bin/ostrel', describe: 'OSTREL_BIN=/usr/bin/ostrel' });
  });

  it('is the image OSTREL_IMAGE names where no binary is named', () => {
    expect(resolveNodeSource({ OSTREL_IMAGE: 'ostrel:0.1.0' }, '0.1.0')).toEqual({
      kind: 'image',
      reference: 'ostrel:0.1.0',
      describe: 'OSTREL_IMAGE=ostrel:0.1.0',
    });
  });

  it('is the released image of the version of the sdk where neither is named', () => {
    expect(resolveNodeSource({}, '0.3.1')).toEqual({
      kind: 'image',
      reference: 'ghcr.io/naharoo/ostrel:0.3.1',
      describe: 'the released image ghcr.io/naharoo/ostrel:0.3.1',
    });
  });

  it.each(['OSTREL_BIN', 'OSTREL_IMAGE'])('is refused where %s is set and empty', (name) => {
    expect(() => resolveNodeSource({ [name]: '' }, '0.1.0')).toThrow(
      new NodeSourceError(`\`${name}\` is set and empty; unset it or name what it takes`),
    );
  });
});
