const CALL_ID = /^c_[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const PROTOBUF_IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_]*$/;
const GROUP_NAME_MAX_BYTES = 63;
const RESERVED_NAMES = ['authorization', 'traceparent', 'tracestate', 'baggage'];
const RESERVED_PREFIXES = ['ostrel-', 'grpc-'];

/** Whether the text is `c_` and a lowercase hyphenated version 7 UUID. */
export function isCallId(text: string): boolean {
  return CALL_ID.test(text);
}

/** An op id split into its parts. */
export interface OpIdParts {
  readonly package: string;
  readonly service: string;
  readonly method: string;
}

export type OpIdRead =
  { readonly ok: true; readonly parts: OpIdParts } | { readonly ok: false; readonly why: string };

const bad = (why: string): OpIdRead => ({ ok: false, why });

function isPositiveNumber(text: string): boolean {
  return /^[1-9][0-9]*$/.test(text);
}

function isMajorVersion(segment: string): boolean {
  const matched = /^v([0-9]*)(.*)$/.exec(segment);
  if (matched === null) {
    return false;
  }
  const [, major = '', preRelease = ''] = matched;
  if (!isPositiveNumber(major)) {
    return false;
  }
  if (preRelease === '') {
    return true;
  }
  const number = preRelease.startsWith('alpha')
    ? preRelease.slice('alpha'.length)
    : preRelease.startsWith('beta')
      ? preRelease.slice('beta'.length)
      : undefined;
  return number !== undefined && isPositiveNumber(number);
}

function packageError(text: string): string | undefined {
  const segment = text.split('.').find((each) => !PROTOBUF_IDENTIFIER.test(each));
  if (segment !== undefined) {
    return `contract package segment \`${segment}\` is not a protobuf identifier`;
  }
  const last = text.slice(text.lastIndexOf('.') + 1);
  return isMajorVersion(last)
    ? undefined
    : `contract package must end with a major version segment such as \`v1\` or \`v2beta1\`, found \`${last}\``;
}

/**
 * The op id as `OpId::from_str` of the Rust SDK reads it, in its order of checks and with its words: split at the first
 * `/`, the package from the service at the last `.` before it.
 */
export function readOpId(text: string): OpIdRead {
  if (text === '') {
    return bad('OpId is empty');
  }
  const slash = text.indexOf('/');
  if (slash < 0) {
    return bad('OpId must separate the service from the method with `/`');
  }
  const method = text.slice(slash + 1);
  if (method === '') {
    return bad('OpId has no method after `/`');
  }
  const qualified = text.slice(0, slash);
  const dot = qualified.lastIndexOf('.');
  if (dot < 0) {
    return bad('OpId has no package before the service');
  }
  const service = qualified.slice(dot + 1);
  if (service === '') {
    return bad('OpId has no service before `/`');
  }
  const pack = qualified.slice(0, dot);
  if (pack === '') {
    return bad('OpId has no package before the service');
  }
  if (!PROTOBUF_IDENTIFIER.test(service)) {
    return bad(`OpId service \`${service}\` is not a protobuf identifier`);
  }
  if (!PROTOBUF_IDENTIFIER.test(method)) {
    return bad(`OpId method \`${method}\` is not a protobuf identifier`);
  }
  const why = packageError(pack);
  return why === undefined
    ? { ok: true, parts: { package: pack, service, method } }
    : bad(`OpId package is invalid: ${why}`);
}

/** Whether the text is an op id, which is what `OpId::from_str` of the Rust SDK accepts. */
export function isOpId(text: string): boolean {
  return readOpId(text).ok;
}

function isFirstCharacter(character: string): boolean {
  return /^[a-z0-9]$/.test(character);
}

function isLaterCharacter(character: string): boolean {
  return /^[a-z0-9._-]$/.test(character);
}

/** Why the text is no group name (1 to 63 bytes of `[a-z0-9._-]`, starting with `[a-z0-9]`), or nothing if it is one. */
export function groupNameError(text: string): string | undefined {
  const characters = Array.from(text);
  const [first, ...later] = characters;
  if (first === undefined) {
    return 'group name is empty';
  }
  const bytes = new TextEncoder().encode(text).length;
  if (bytes > GROUP_NAME_MAX_BYTES) {
    return `group name is ${String(bytes)} bytes long, longer than ${String(GROUP_NAME_MAX_BYTES)}`;
  }
  if (!isFirstCharacter(first)) {
    return `group name must start with a lowercase ASCII letter or digit, found ${JSON.stringify(first)}`;
  }
  let position = first.length;
  for (const character of later) {
    if (!isLaterCharacter(character)) {
      return `group name may contain only lowercase ASCII letters, digits, \`.\`, \`_\` and \`-\`, found ${JSON.stringify(character)} at byte ${String(position)}`;
    }
    position += character.length;
  }
  return undefined;
}

/** Why the text is no name of a custom metadata entry, or nothing if it is one. */
export function isMetadataNameError(name: string): string | undefined {
  if (name === '') {
    return 'a metadata name is empty';
  }
  if (name !== name.toLowerCase()) {
    return 'a metadata name must be lowercase';
  }
  const illegal = Array.from(name).find((character) => !/^[a-z0-9_.-]$/.test(character));
  if (illegal !== undefined) {
    return `a metadata name must not contain ${JSON.stringify(illegal)}`;
  }
  if (
    RESERVED_NAMES.includes(name) ||
    RESERVED_PREFIXES.some((prefix) => name.startsWith(prefix))
  ) {
    return 'the name is one Ostrel keeps for itself and never forwards';
  }
  return undefined;
}
