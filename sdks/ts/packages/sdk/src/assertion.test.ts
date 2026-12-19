import { generateKeyPairSync, verify, type JsonWebKey } from 'node:crypto';
import { inspect } from 'node:util';

import { describe, expect, it } from 'vitest';

import { ClientId, Endpoint } from './config.js';
import { PrivateKey, PrivateKeyError } from './assertion.js';

const TOKEN_ENDPOINT = Endpoint.parse('https://ostrel.internal.acme.com/oauth2/token');
const CLIENT = ClientId.parse('partner-gateway');
const NOW_MS = 1_800_000_000_000;

function ed25519() {
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  return { jwk: { ...privateKey.export({ format: 'jwk' }), kid: 'ed-1' }, publicKey };
}
function es256() {
  const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
  return { jwk: { ...privateKey.export({ format: 'jwk' }), kid: 'ec-1' }, publicKey };
}
function rsa() {
  const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
  return { jwk: { ...privateKey.export({ format: 'jwk' }), kid: 'rsa-1' }, publicKey };
}

function parts(assertion: string): {
  header: Record<string, unknown>;
  claims: Record<string, unknown>;
  input: string;
  signature: Buffer;
} {
  const [header, claims, signature] = assertion.split('.') as [string, string, string];
  const decode = (text: string): Record<string, unknown> =>
    JSON.parse(Buffer.from(text, 'base64url').toString()) as Record<string, unknown>;
  return {
    header: decode(header),
    claims: decode(claims),
    input: `${header}.${claims}`,
    signature: Buffer.from(signature, 'base64url'),
  };
}

function signed(key: PrivateKey, jti = 'jti-1'): ReturnType<typeof parts> {
  return parts(key.assertion(CLIENT, TOKEN_ENDPOINT, NOW_MS, jti));
}

function refused(jwk: unknown): PrivateKeyError {
  try {
    PrivateKey.fromJwk(typeof jwk === 'string' ? jwk : JSON.stringify(jwk));
  } catch (error) {
    return error as PrivateKeyError;
  }
  throw new Error('the key was accepted');
}

const without = (jwk: JsonWebKey, member: string): JsonWebKey =>
  Object.fromEntries(Object.entries(jwk).filter(([name]) => name !== member));

describe('an assertion', () => {
  it('is signed by an Ed25519 key as EdDSA, and its public key verifies it', () => {
    const { jwk, publicKey } = ed25519();
    const jws = signed(PrivateKey.fromJwk(JSON.stringify(jwk)));
    expect(jws.header).toEqual({ alg: 'EdDSA', kid: 'ed-1' });
    expect(verify(null, Buffer.from(jws.input), publicKey, jws.signature)).toBe(true);
  });

  it('is signed by a P-256 key as ES256 in the fixed 64-byte form, and its public key verifies it', () => {
    const { jwk, publicKey } = es256();
    const jws = signed(PrivateKey.fromJwk(JSON.stringify(jwk)));
    expect(jws.header).toEqual({ alg: 'ES256', kid: 'ec-1' });
    expect(jws.signature).toHaveLength(64);
    expect(
      verify(
        'sha256',
        Buffer.from(jws.input),
        { key: publicKey, dsaEncoding: 'ieee-p1363' },
        jws.signature,
      ),
    ).toBe(true);
  });

  it('is signed by an RSA key as RS256, and its public key verifies it', () => {
    const { jwk, publicKey } = rsa();
    const jws = signed(PrivateKey.fromJwk(JSON.stringify(jwk)));
    expect(jws.header).toEqual({ alg: 'RS256', kid: 'rsa-1' });
    expect(verify('sha256', Buffer.from(jws.input), publicKey, jws.signature)).toBe(true);
  });

  it('is not verified by the key of another client', () => {
    const jws = signed(PrivateKey.fromJwk(JSON.stringify(ed25519().jwk)));
    expect(verify(null, Buffer.from(jws.input), ed25519().publicKey, jws.signature)).toBe(false);
  });

  it('names the client as issuer and subject, the token endpoint, a minute ahead, and the jti', () => {
    const jws = signed(PrivateKey.fromJwk(JSON.stringify(ed25519().jwk)), 'the-jti');
    expect(jws.claims).toEqual({
      iss: 'partner-gateway',
      sub: 'partner-gateway',
      aud: 'https://ostrel.internal.acme.com/oauth2/token',
      exp: NOW_MS / 1000 + 60,
      jti: 'the-jti',
    });
  });

  it('rounds the expiry down to a whole second', () => {
    const key = PrivateKey.fromJwk(JSON.stringify(ed25519().jwk));
    expect(parts(key.assertion(CLIENT, TOKEN_ENDPOINT, NOW_MS + 999, 'j')).claims['exp']).toBe(
      NOW_MS / 1000 + 60,
    );
  });

  it('carries no kid when the key has none', () => {
    const jwk = without(ed25519().jwk, 'kid');
    expect(signed(PrivateKey.fromJwk(JSON.stringify(jwk))).header).toEqual({ alg: 'EdDSA' });
  });

  it('names the key by the key id given beside it, not by the kid of the JWK', () => {
    const key = PrivateKey.fromJwk(JSON.stringify(ed25519().jwk)).withKeyId('rotated-7');
    expect(signed(key).header).toEqual({ alg: 'EdDSA', kid: 'rotated-7' });
    expect(key.keyId).toBe('rotated-7');
  });
});

describe('a private key', () => {
  it('prints nothing of itself', () => {
    const { jwk } = ed25519();
    const key = PrivateKey.fromJwk(JSON.stringify(jwk));
    for (const printed of [
      String(key),
      JSON.stringify(key),
      JSON.stringify({ key }),
      inspect(key),
    ]) {
      expect(printed).not.toContain(String(jwk.d));
    }
    expect(String(key)).toBe('PrivateKey(<redacted>)');
  });

  it('equals the key made from the same JWK and the same key id only', () => {
    const { jwk } = ed25519();
    const text = JSON.stringify(jwk);
    expect(PrivateKey.fromJwk(text).equals(PrivateKey.fromJwk(text))).toBe(true);
    expect(PrivateKey.fromJwk(text).equals(PrivateKey.fromJwk(text).withKeyId('other'))).toBe(
      false,
    );
    expect(PrivateKey.fromJwk(text).equals(PrivateKey.fromJwk(JSON.stringify(ed25519().jwk)))).toBe(
      false,
    );
  });
});

describe('a JWK that is no private key the sdk signs with', () => {
  it('is refused as no JSON when it is not JSON', () => {
    expect(refused('not json')).toEqual(new PrivateKeyError('it is no JSON object'));
  });

  it.each(['[]', '"text"', '7', 'null'])('is refused as no JSON object when it is %s', (text) => {
    expect(refused(text)).toEqual(new PrivateKeyError('it is no JSON object'));
  });

  it('is refused without a key type', () => {
    expect(refused(without(ed25519().jwk, 'kty'))).toEqual(new PrivateKeyError('it has no `kty`'));
  });

  it('is refused as a symmetric key', () => {
    expect(refused({ kty: 'oct', k: 'AAAA' })).toEqual(
      new PrivateKeyError(
        'its key type `oct` is not one the sdk signs with; use `OKP`, `EC` or `RSA`',
      ),
    );
  });

  it('is refused for an OKP key of another curve', () => {
    expect(refused({ ...ed25519().jwk, crv: 'X25519' })).toEqual(
      new PrivateKeyError(
        'its curve `X25519` is not one the sdk signs with; use `Ed25519` or `P-256`',
      ),
    );
  });

  it('is refused for an EC key of another curve', () => {
    expect(refused({ ...es256().jwk, crv: 'P-384' })).toEqual(
      new PrivateKeyError(
        'its curve `P-384` is not one the sdk signs with; use `Ed25519` or `P-256`',
      ),
    );
  });

  it('is refused as a public key for want of its private part', () => {
    expect(refused(without(ed25519().jwk, 'd'))).toEqual(new PrivateKeyError('it has no `d`'));
  });

  it('is refused for an EC key without a coordinate', () => {
    expect(refused(without(es256().jwk, 'y'))).toEqual(new PrivateKeyError('it has no `y`'));
  });

  it.each(['n', 'e', 'd', 'p', 'q', 'dp', 'dq', 'qi'])(
    'is refused for an RSA key without `%s`',
    (member) => {
      expect(refused(without(rsa().jwk, member))).toEqual(
        new PrivateKeyError(`it has no \`${member}\``),
      );
    },
  );

  it('is refused when a member is no base64url text', () => {
    expect(refused({ ...ed25519().jwk, d: '***' })).toEqual(
      new PrivateKeyError('its `d` is no base64url text'),
    );
  });

  it('is refused when a member is no string', () => {
    expect(refused({ ...ed25519().jwk, d: 7 })).toEqual(
      new PrivateKeyError('its `d` is no base64url text'),
    );
  });

  it('is refused when its Ed25519 private part does not belong to its public part', () => {
    expect(refused({ ...ed25519().jwk, x: ed25519().jwk.x })).toEqual(
      new PrivateKeyError('its members do not make a usable private key'),
    );
  });

  it('is refused when its P-256 private part does not belong to its public part', () => {
    const other = es256().jwk;
    expect(refused({ ...es256().jwk, x: other.x, y: other.y })).toEqual(
      new PrivateKeyError('its members do not make a usable private key'),
    );
  });

  it('is refused when its RSA parts do not fit together', () => {
    const other = rsa().jwk;
    expect(refused({ ...rsa().jwk, n: other.n })).toEqual(
      new PrivateKeyError('its members do not make a usable private key'),
    );
  });

  it('is refused when its RSA modulus is too small to sign with safely', () => {
    const { privateKey } = generateKeyPairSync('rsa', { modulusLength: 1024 });
    expect(refused(privateKey.export({ format: 'jwk' }))).toEqual(
      new PrivateKeyError('its members do not make a usable private key'),
    );
  });

  it('is refused without quoting the key in its message', () => {
    const { jwk } = ed25519();
    const error = refused({ ...jwk, x: jwk.d });
    expect(error.message).not.toContain(String(jwk.d));
  });
});
