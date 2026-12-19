import { readOpId, type OpIdParts } from './ids.js';

/** Rust's order of `str` and `String`: by the bytes of their UTF-8, which is not the order of UTF-16 code units. */
export function compareUtf8(left: string, right: string): number {
  return Buffer.compare(Buffer.from(left, 'utf8'), Buffer.from(right, 'utf8'));
}

/** The strings in Rust's order, as a new list. */
export function sortedUtf8(texts: readonly string[]): string[] {
  return [...texts].sort(compareUtf8);
}

function partsOf(text: string): OpIdParts {
  const read = readOpId(text);
  if (!read.ok) {
    throw new RangeError(`\`${text}\` is no op id: ${read.why}`);
  }
  return read.parts;
}

/**
 * Rust's `Ord` on `OpId`: the package, then the service, then the method, each by the bytes of its UTF-8. This is not the
 * order of the texts, which differs where a package is a prefix of another.
 */
export function compareOpIds(left: string, right: string): number {
  const a = partsOf(left);
  const b = partsOf(right);
  return (
    compareUtf8(a.package, b.package) ||
    compareUtf8(a.service, b.service) ||
    compareUtf8(a.method, b.method)
  );
}

/** The op ids in the order a responder's registration lists them, as a new list. */
export function sortedOps(ops: readonly string[]): string[] {
  return [...ops].sort(compareOpIds);
}
