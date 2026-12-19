/** Where a test kit takes its node from: a binary run as `ostrel dev`, or an image run by docker. */
export type NodeSource =
  | { readonly kind: 'binary'; readonly path: string; readonly describe: string }
  | { readonly kind: 'image'; readonly reference: string; readonly describe: string };

/** Why no node could be chosen. */
export class NodeSourceError extends Error {
  override readonly name = 'NodeSourceError';
}

const RELEASED_IMAGE = 'ghcr.io/naharoo/ostrel';

function named(
  environment: Readonly<Record<string, string | undefined>>,
  name: string,
): string | undefined {
  const value = environment[name];
  if (value === '') {
    throw new NodeSourceError(`\`${name}\` is set and empty; unset it or name what it takes`);
  }
  return value;
}

/**
 * The node a kit starts: `OSTREL_BIN`, else `OSTREL_IMAGE`, else the released image of `version`. It never falls back
 * from one to another.
 */
export function resolveNodeSource(
  environment: Readonly<Record<string, string | undefined>>,
  version: string,
): NodeSource {
  const binary = named(environment, 'OSTREL_BIN');
  const image = named(environment, 'OSTREL_IMAGE');
  if (binary !== undefined) {
    return { kind: 'binary', path: binary, describe: `OSTREL_BIN=${binary}` };
  }
  if (image !== undefined) {
    return { kind: 'image', reference: image, describe: `OSTREL_IMAGE=${image}` };
  }
  const reference = `${RELEASED_IMAGE}:${version}`;
  return { kind: 'image', reference, describe: `the released image ${reference}` };
}
