import {
  createPrivateKey,
  createPublicKey,
  sign,
  verify,
  type JsonWebKey,
  type KeyObject,
} from 'node:crypto';
import { inspect } from 'node:util';

import type { ClientId, Endpoint } from './config.js';

const LIFETIME_SECONDS = 60;
const RSA_MODULUS_BITS = { min: 2048, max: 8192 } as const;
const PROBE = Buffer.from('ostrel');
const BASE64URL = /^[A-Za-z0-9_-]*$/;

/** Why a JWK is no private key the sdk can sign with. It never quotes the key. */
export class PrivateKeyError extends Error {
  override readonly name = 'PrivateKeyError';
}

type Algorithm = 'EdDSA' | 'ES256' | 'RS256';

/** The private key a client signs its assertions with. Never printed, so no value formatted for a log can carry it. */
export class PrivateKey {
  readonly #jwk: string;
  readonly #key: KeyObject;
  readonly #algorithm: Algorithm;
  readonly keyId: string | undefined;

  private constructor(
    jwk: string,
    key: KeyObject,
    algorithm: Algorithm,
    keyId: string | undefined,
  ) {
    this.#jwk = jwk;
    this.#key = key;
    this.#algorithm = algorithm;
    this.keyId = keyId;
  }

  /** The key a JWK holds: an Ed25519 (`OKP`), an ES256 (`EC`, `P-256`) or an RS256 (`RSA`) private key. */
  static fromJwk(text: string): PrivateKey {
    const jwk = parseObject(text);
    const kty = textMember(jwk, 'kty');
    const parts =
      kty === 'OKP'
        ? members(jwk, 'Ed25519', ['x'], ['d'])
        : kty === 'EC'
          ? members(jwk, 'P-256', ['x', 'y'], ['d'])
          : kty === 'RSA'
            ? rsaMembers(jwk)
            : fail(
                `its key type \`${kty}\` is not one the sdk signs with; use \`OKP\`, \`EC\` or \`RSA\``,
              );
    const algorithm: Algorithm = kty === 'OKP' ? 'EdDSA' : kty === 'EC' ? 'ES256' : 'RS256';
    const key = usableKey(algorithm, parts);
    const kid = jwk['kid'];
    return new PrivateKey(text, key, algorithm, typeof kid === 'string' ? kid : undefined);
  }

  /** The same key naming itself `keyId` in the assertions it signs, instead of by the `kid` of its JWK. */
  withKeyId(keyId: string): PrivateKey {
    return new PrivateKey(this.#jwk, this.#key, this.#algorithm, keyId);
  }

  /** The assertion of `client` for `tokenEndpoint`, signed at `nowMs` of wall time. */
  assertion(client: ClientId, tokenEndpoint: Endpoint, nowMs: number, jti: string): string {
    const header = {
      alg: this.#algorithm,
      ...(this.keyId === undefined ? {} : { kid: this.keyId }),
    };
    const claims = {
      iss: client.value,
      sub: client.value,
      aud: tokenEndpoint.href,
      exp: Math.floor(nowMs / 1000) + LIFETIME_SECONDS,
      jti,
    };
    const input = `${encode(header)}.${encode(claims)}`;
    return `${input}.${signWith(this.#algorithm, this.#key, Buffer.from(input)).toString('base64url')}`;
  }

  equals(other: PrivateKey): boolean {
    return this.#jwk === other.#jwk && this.keyId === other.keyId;
  }

  toString(): string {
    return 'PrivateKey(<redacted>)';
  }

  toJSON(): string {
    return this.toString();
  }

  [inspect.custom](): string {
    return this.toString();
  }
}

function fail(message: string): never {
  throw new PrivateKeyError(message);
}

function encode(value: object): string {
  return Buffer.from(JSON.stringify(value)).toString('base64url');
}

function parseObject(text: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return fail('it is no JSON object');
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    return fail('it is no JSON object');
  }
  return parsed as Record<string, unknown>;
}

function textMember(jwk: Record<string, unknown>, member: string): string {
  if (!(member in jwk)) {
    return fail(`it has no \`${member}\``);
  }
  const value = jwk[member];
  return typeof value === 'string' ? value : fail(`its \`${member}\` is no base64url text`);
}

function bytesMember(jwk: Record<string, unknown>, member: string): string {
  const text = textMember(jwk, member);
  return BASE64URL.test(text) && text.length % 4 !== 1
    ? text
    : fail(`its \`${member}\` is no base64url text`);
}

interface KeyParts {
  readonly kty: 'OKP' | 'EC' | 'RSA';
  readonly crv?: string;
  readonly publicMembers: Readonly<Record<string, string>>;
  readonly privateMembers: Readonly<Record<string, string>>;
}

function members(
  jwk: Record<string, unknown>,
  curve: 'Ed25519' | 'P-256',
  publicNames: readonly string[],
  privateNames: readonly string[],
): KeyParts {
  const crv = textMember(jwk, 'crv');
  if (crv !== curve) {
    return fail(`its curve \`${crv}\` is not one the sdk signs with; use \`Ed25519\` or \`P-256\``);
  }
  const read = (names: readonly string[]): Record<string, string> =>
    Object.fromEntries(names.map((name) => [name, bytesMember(jwk, name)]));
  const publicMembers = read(publicNames);
  return {
    kty: curve === 'Ed25519' ? 'OKP' : 'EC',
    crv,
    publicMembers,
    privateMembers: read(privateNames),
  };
}

function rsaMembers(jwk: Record<string, unknown>): KeyParts {
  const read = (names: readonly string[]): Record<string, string> =>
    Object.fromEntries(names.map((name) => [name, bytesMember(jwk, name)]));
  const publicMembers = read(['n', 'e']);
  return { kty: 'RSA', publicMembers, privateMembers: read(['d', 'p', 'q', 'dp', 'dq', 'qi']) };
}

function jwkOf(parts: KeyParts, withPrivate: boolean): JsonWebKey {
  return {
    kty: parts.kty,
    ...(parts.crv === undefined ? {} : { crv: parts.crv }),
    ...parts.publicMembers,
    ...(withPrivate ? parts.privateMembers : {}),
  };
}

function signWith(algorithm: Algorithm, key: KeyObject, data: Buffer): Buffer {
  switch (algorithm) {
    case 'EdDSA':
      return sign(null, data, key);
    case 'ES256':
      return sign('sha256', data, { key, dsaEncoding: 'ieee-p1363' });
    case 'RS256':
      return sign('sha256', data, key);
  }
}

function verifyWith(
  algorithm: Algorithm,
  key: KeyObject,
  data: Buffer,
  signature: Buffer,
): boolean {
  switch (algorithm) {
    case 'EdDSA':
      return verify(null, data, key, signature);
    case 'ES256':
      return verify('sha256', data, { key, dsaEncoding: 'ieee-p1363' }, signature);
    case 'RS256':
      return verify('sha256', data, key, signature);
  }
}

/** The key the members make, which signs a probe the public members verify: parts that do not belong together fail. */
function usableKey(algorithm: Algorithm, parts: KeyParts): KeyObject {
  const rejected = new PrivateKeyError('its members do not make a usable private key');
  try {
    const key = createPrivateKey({ key: jwkOf(parts, true), format: 'jwk' });
    const publicKey = createPublicKey({ key: jwkOf(parts, false), format: 'jwk' });
    const bits = key.asymmetricKeyDetails?.modulusLength;
    if (bits !== undefined && (bits < RSA_MODULUS_BITS.min || bits > RSA_MODULUS_BITS.max)) {
      throw rejected;
    }
    if (!verifyWith(algorithm, publicKey, PROBE, signWith(algorithm, key, PROBE))) {
      throw rejected;
    }
    return key;
  } catch {
    throw rejected;
  }
}
