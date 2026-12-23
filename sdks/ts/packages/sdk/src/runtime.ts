/** The name this SDK sends in the `ostrel-sdk` metadata of every rpc. */
export const SDK_NAME = 'ostrel-ts';

/** The version of this runtime, which a stub's required range is checked against. */
export const SDK_VERSION = '0.2.2';

export type Admission = 'admitted' | 'outside' | 'malformed_range' | 'malformed_runtime';

/** The caret ranges this runtime admits, which a stub is checked against at compile time. */
export type AdmittedRanges = `^${typeof SDK_VERSION}`;

/** `true` where the range is one this runtime admits; no type where it is not, so a stub for another runtime does not compile. */
export type RuntimeAdmits<R extends string> = R extends AdmittedRanges ? true : never;

interface Version {
  readonly major: bigint;
  readonly minor: bigint;
  readonly patch: bigint;
  readonly preRelease: readonly string[] | undefined;
}

const U64_MAX = 2n ** 64n - 1n;
const NUMERIC = /^[0-9]+$/;
const PRE_RELEASE_IDENTIFIER = /^[0-9A-Za-z-]+$/;
const NUMBER = /^[0-9]+/;

function compareIdentifiers(left: string, right: string): number {
  const [leftNumeric, rightNumeric] = [NUMERIC.test(left), NUMERIC.test(right)];
  if (leftNumeric && rightNumeric) {
    return left.length === right.length
      ? compareText(left, right)
      : left.length < right.length
        ? -1
        : 1;
  }
  if (leftNumeric !== rightNumeric) {
    return leftNumeric ? -1 : 1;
  }
  return compareText(left, right);
}

function compareText(left: string, right: string): number {
  return left === right ? 0 : left < right ? -1 : 1;
}

function comparePreReleases(left: readonly string[], right: readonly string[]): number {
  for (let at = 0; ; at += 1) {
    const [own, other] = [left[at], right[at]];
    if (own === undefined || other === undefined) {
      return own === other ? 0 : own === undefined ? -1 : 1;
    }
    const order = compareIdentifiers(own, other);
    if (order !== 0) {
      return order;
    }
  }
}

function atLeast(version: Version, bound: Version): boolean {
  for (const part of ['major', 'minor', 'patch'] as const) {
    if (version[part] !== bound[part]) {
      return version[part] > bound[part];
    }
  }
  if (bound.preRelease === undefined) {
    return true;
  }
  return (
    version.preRelease === undefined ||
    comparePreReleases(version.preRelease, bound.preRelease) >= 0
  );
}

function endOfCaretRange(version: Version): Version {
  const [major, minor, patch] =
    version.major > 0n
      ? [version.major + 1n, 0n, 0n]
      : version.minor > 0n
        ? [0n, version.minor + 1n, 0n]
        : [0n, 0n, version.patch + 1n];
  return { major, minor, patch, preRelease: undefined };
}

function isOfRelease(version: Version, other: Version): boolean {
  return (
    version.major === other.major && version.minor === other.minor && version.patch === other.patch
  );
}

function inRangeFrom(version: Version, lower: Version): boolean {
  if (
    version.preRelease !== undefined &&
    !(lower.preRelease !== undefined && isOfRelease(version, lower))
  ) {
    return false;
  }
  return atLeast(version, lower) && !atLeast(version, endOfCaretRange(lower));
}

function takeNumber(text: string): readonly [bigint, string] | undefined {
  const digits = NUMBER.exec(text)?.[0];
  if (digits === undefined) {
    return undefined;
  }
  const value = BigInt(digits);
  return value > U64_MAX ? undefined : [value, text.slice(digits.length)];
}

function takeDot(text: string): string | undefined {
  return text.startsWith('.') ? text.slice(1) : undefined;
}

function parseVersion(text: string, buildAllowed: boolean): Version | undefined {
  const major = takeNumber(text);
  const afterMajor = major === undefined ? undefined : takeDot(major[1]);
  const minor = afterMajor === undefined ? undefined : takeNumber(afterMajor);
  const afterMinor = minor === undefined ? undefined : takeDot(minor[1]);
  const patch = afterMinor === undefined ? undefined : takeNumber(afterMinor);
  if (major === undefined || minor === undefined || patch === undefined) {
    return undefined;
  }
  let rest = patch[1];
  let preRelease: string[] | undefined;
  if (rest.startsWith('-')) {
    const [pre = '', ...build] = rest.slice(1).split('+');
    const identifiers = pre.split('.');
    if (!identifiers.every((identifier) => PRE_RELEASE_IDENTIFIER.test(identifier))) {
      return undefined;
    }
    preRelease = identifiers;
    rest = build.length === 0 ? '' : `+${build.join('+')}`;
  }
  if (rest !== '' && !(rest.startsWith('+') && buildAllowed)) {
    return undefined;
  }
  return { major: major[0], minor: minor[0], patch: patch[0], preRelease };
}

/** Whether `runtime` is in the caret range `required`, or why it cannot be said. */
export function admission(required: string, runtime: string): Admission {
  const lower = required.startsWith('^') ? parseVersion(required.slice(1), false) : undefined;
  if (lower === undefined) {
    return 'malformed_range';
  }
  const linked = parseVersion(runtime, true);
  if (linked === undefined) {
    return 'malformed_runtime';
  }
  return inRangeFrom(linked, lower) ? 'admitted' : 'outside';
}

/** Throws where the generated code was generated for a runtime this one is not. */
export function requireRuntime(required: string, runtime: string = SDK_VERSION): void {
  switch (admission(required, runtime)) {
    case 'admitted':
      return;
    case 'outside':
      throw new Error(
        `the generated code needs another version of @naharoo/ostrel-sdk than the ${runtime} linked: it names ${required}`,
      );
    case 'malformed_range':
      throw new Error(
        `the generated code declares no runtime range of the form ^MAJOR.MINOR.PATCH[-PRE]: it names ${required}`,
      );
    case 'malformed_runtime':
      throw new Error('the linked @naharoo/ostrel-sdk has no version');
  }
}
