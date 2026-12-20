import type { TraceState } from '@opentelemetry/api';

const MAX_MEMBERS = 32;
const MAX_TEXT = 256;
const LOWER_HEX = /^[0-9a-f]+$/;
const TOKEN = /^[A-Za-z0-9!#$%&'*+\-.^_`|~]+$/;

/** Whether a baggage key is an HTTP token, the only kind the Rust runtime holds and sends. */
export function isBaggageKey(key: string): boolean {
  return TOKEN.test(key);
}
const STATE_KEY = /^[a-z0-9][a-z0-9_\-*/]*(@([a-z0-9][a-z0-9_\-*/]*)?)?$/;

export interface Traceparent {
  readonly traceId: string;
  readonly spanId: string;
  readonly flags: number;
}

function isLowerHex(text: string, length: number): boolean {
  return text.length === length && LOWER_HEX.test(text);
}

/**
 * A traceparent of the one version the node writes: four fields, lower-case hex of the exact lengths, neither id
 * all zero. A later version is refused, as the Rust runtime refuses it.
 */
export function parseTraceparent(text: string): Traceparent | undefined {
  const fields = text.split('-');
  const [version, traceId, spanId, flags] = fields;
  if (
    fields.length !== 4 ||
    version !== '00' ||
    traceId === undefined ||
    spanId === undefined ||
    flags === undefined ||
    !isLowerHex(traceId, 32) ||
    !isLowerHex(spanId, 16) ||
    !isLowerHex(flags, 2) ||
    /^0+$/.test(traceId) ||
    /^0+$/.test(spanId)
  ) {
    return undefined;
  }
  return { traceId, spanId, flags: Number.parseInt(flags, 16) };
}

function validStateKey(key: string): boolean {
  // The Rust runtime takes an empty key for one, and so does this, so that the same tracestate is none in both.
  if (key === '') {
    return true;
  }
  if (key.length > MAX_TEXT || !STATE_KEY.test(key)) {
    return false;
  }
  const at = key.indexOf('@');
  return at === -1 || key.length - at - 1 <= 13;
}

function validStateValue(value: string): boolean {
  return Buffer.byteLength(value) <= MAX_TEXT && !value.includes(',') && !value.includes('=');
}

class ParsedTraceState implements TraceState {
  readonly #members: readonly (readonly [string, string])[];

  constructor(members: readonly (readonly [string, string])[]) {
    this.#members = members;
  }

  set(key: string, value: string): TraceState {
    if (!validStateKey(key) || !validStateValue(value)) {
      return this;
    }
    const others = this.#members.filter(([name]) => name !== key);
    const first: readonly [string, string] = [key, value];
    return new ParsedTraceState([first, ...others].slice(0, MAX_MEMBERS));
  }

  unset(key: string): TraceState {
    return new ParsedTraceState(this.#members.filter(([name]) => name !== key));
  }

  get(key: string): string | undefined {
    return this.#members.find(([name]) => name === key)?.[1];
  }

  serialize(): string {
    return this.#members.map(([key, value]) => `${key}=${value}`).join(',');
  }
}

export const EMPTY_TRACE_STATE: TraceState = new ParsedTraceState([]);

/**
 * A tracestate, all or nothing: where one member is not one, the whole is none, which the Rust runtime does too. A
 * library that keeps the members that are valid is not used for that reason.
 */
export function parseTraceState(text: string): TraceState | undefined {
  if (text === '') {
    return EMPTY_TRACE_STATE;
  }
  const members: [string, string][] = [];
  for (const piece of text.split(',').slice(0, MAX_MEMBERS)) {
    const member = piece.replace(/^[ \t]+|[ \t]+$/g, '');
    if (member === '') {
      continue;
    }
    const equals = member.indexOf('=');
    if (equals === -1) {
      return undefined;
    }
    const key = member.slice(0, equals);
    const value = member.slice(equals).replace(/^=+/, '');
    if (!validStateKey(key) || !validStateValue(value)) {
      return undefined;
    }
    members.push([key, value]);
  }
  return new ParsedTraceState(members);
}

const STRICT_UTF8 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

function hexDigit(byte: number | undefined): number | undefined {
  if (byte === undefined) {
    return undefined;
  }
  const character = String.fromCharCode(byte);
  return /^[0-9a-fA-F]$/.test(character) ? Number.parseInt(character, 16) : undefined;
}

function percentDecoded(text: string): string | undefined {
  const input = Buffer.from(text, 'utf8');
  const bytes: number[] = [];
  for (let at = 0; at < input.length; at += 1) {
    const byte = input[at];
    if (byte === 0x25) {
      const high = hexDigit(input[at + 1]);
      const low = hexDigit(input[at + 2]);
      if (high === undefined || low === undefined) {
        return undefined;
      }
      bytes.push(high * 16 + low);
      at += 2;
    } else if (byte !== undefined) {
      bytes.push(byte);
    }
  }
  try {
    return STRICT_UTF8.decode(Uint8Array.from(bytes));
  } catch {
    return undefined;
  }
}

export type BaggageMember = readonly [key: string, value: string, properties: string];

/**
 * The members of a baggage header that are members: split at commas, the properties at the first semicolon, the key
 * and value at the first equal sign, all trimmed. A member without an equal sign, with a key that is no token or with
 * a value that does not decode is dropped, and only it.
 */
export function decodeBaggage(text: string): BaggageMember[] {
  const members: BaggageMember[] = [];
  for (const member of text.split(',')) {
    const semicolon = member.indexOf(';');
    const pair = semicolon === -1 ? member : member.slice(0, semicolon);
    const properties = semicolon === -1 ? '' : member.slice(semicolon + 1);
    const equals = pair.indexOf('=');
    if (equals === -1) {
      continue;
    }
    const key = pair.slice(0, equals).trim();
    const value = percentDecoded(pair.slice(equals + 1).trim());
    if (value !== undefined && isBaggageKey(key)) {
      members.push([key, value, properties.trim()]);
    }
  }
  return members;
}
