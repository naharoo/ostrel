const PROTOBUF_IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_]*$/;
const POSITIVE_NUMBER = /^[1-9][0-9]*$/;
const MAJOR_VERSION = /^v([0-9]+)(?:(alpha|beta)([0-9]+))?$/;

/** Why a text is no op id. */
export class OpIdError extends Error {
  override readonly name = 'OpIdError';
}

/** The parts of an op id, `<package>.<Service>/<Method>`. */
export interface ParsedOpId {
  readonly contract: string;
  readonly service: string;
  readonly method: string;
}

function isMajorVersion(segment: string): boolean {
  const parts = MAJOR_VERSION.exec(segment);
  if (parts === null) {
    return false;
  }
  const [, major = '', kind, number = ''] = parts;
  return POSITIVE_NUMBER.test(major) && (kind === undefined || POSITIVE_NUMBER.test(number));
}

function contractError(contract: string): string | undefined {
  if (contract === '') {
    return 'contract package is empty';
  }
  const segments = contract.split('.');
  const invalid = segments.find((segment) => !PROTOBUF_IDENTIFIER.test(segment));
  if (invalid !== undefined) {
    return `contract package segment \`${invalid}\` is not a protobuf identifier`;
  }
  const last = segments.at(-1) ?? contract;
  return isMajorVersion(last)
    ? undefined
    : `contract package must end with a major version segment such as \`v1\` or \`v2beta1\`, found \`${last}\``;
}

/** The parts of the op id, or the {@link OpIdError} that says why the text is none. */
export function parseOpId(text: string): ParsedOpId {
  if (text === '') {
    throw new OpIdError('OpId is empty');
  }
  const slash = text.indexOf('/');
  if (slash < 0) {
    throw new OpIdError('OpId must separate the service from the method with `/`');
  }
  const qualified = text.slice(0, slash);
  const method = text.slice(slash + 1);
  if (method === '') {
    throw new OpIdError('OpId has no method after `/`');
  }
  const dot = qualified.lastIndexOf('.');
  if (dot < 0) {
    throw new OpIdError('OpId has no package before the service');
  }
  const service = qualified.slice(dot + 1);
  const contract = qualified.slice(0, dot);
  if (service === '') {
    throw new OpIdError('OpId has no service before `/`');
  }
  if (contract === '') {
    throw new OpIdError('OpId has no package before the service');
  }
  if (!PROTOBUF_IDENTIFIER.test(service)) {
    throw new OpIdError(`OpId service \`${service}\` is not a protobuf identifier`);
  }
  if (!PROTOBUF_IDENTIFIER.test(method)) {
    throw new OpIdError(`OpId method \`${method}\` is not a protobuf identifier`);
  }
  const fault = contractError(contract);
  if (fault !== undefined) {
    throw new OpIdError(`OpId package is invalid: ${fault}`);
  }
  return { contract, service, method };
}
