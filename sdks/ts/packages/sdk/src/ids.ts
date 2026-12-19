const CALL_ID = /^c_[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const PROTOBUF_IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_]*$/;
const MAJOR_VERSION = /^v[0-9]+((alpha|beta)[0-9]+)?$/;
const GROUP_NAME_MAX_BYTES = 63;
const RESERVED_NAMES = ['authorization', 'traceparent', 'tracestate', 'baggage'];
const RESERVED_PREFIXES = ['ostrel-', 'grpc-'];

/** Whether the text is `c_` and a lowercase hyphenated version 7 UUID. */
export function isCallId(text: string): boolean {
  return CALL_ID.test(text);
}

/** Whether the text is a contract package ending in a major version, a service, `/` and a method. */
export function isOpId(text: string): boolean {
  const [qualified, method, ...rest] = text.split('/');
  if (qualified === undefined || method === undefined || rest.length > 0) {
    return false;
  }
  const names = qualified.split('.');
  const service = names.pop();
  const lastOfPackage = names.at(-1);
  return (
    service !== undefined &&
    PROTOBUF_IDENTIFIER.test(service) &&
    PROTOBUF_IDENTIFIER.test(method) &&
    lastOfPackage !== undefined &&
    MAJOR_VERSION.test(lastOfPackage) &&
    names.every((segment) => PROTOBUF_IDENTIFIER.test(segment))
  );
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
