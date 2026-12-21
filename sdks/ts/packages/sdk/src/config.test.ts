import { generateKeyPairSync } from 'node:crypto';
import { inspect } from 'node:util';

import { describe, expect, it } from 'vitest';

import { PrivateKey, PrivateKeyError } from './assertion.js';
import { Bounds } from './bounds.js';
import {
  ClientId,
  ClientSecret,
  ConfigError,
  Endpoint,
  EndpointError,
  PROCESS_ENVIRONMENT,
  resolve,
  type Config,
  type Environment,
  type Settings,
} from './config.js';

class FakeEnvironment implements Environment {
  readonly vars = new Map<string, string>();
  readonly files = new Map<string, string>();
  readonly unreadable = new Set<string>();

  with(key: string, value: string): this {
    this.vars.set(key, value);
    return this;
  }
  holding(path: string, contents: string): this {
    this.files.set(path, contents);
    return this;
  }
  var(key: string): string | undefined {
    return this.vars.get(key);
  }
  fileExists(path: string): boolean {
    return this.files.has(path);
  }
  readFile(path: string): string {
    const contents = this.files.get(path);
    if (contents === undefined) {
      throw Object.assign(new Error('no such file'), { code: 'ENOENT' });
    }
    return contents;
  }
  resolve(settings: Settings = {}): Config {
    return resolve(settings, this);
  }
}

const withASecret = (): FakeEnvironment =>
  new FakeEnvironment()
    .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
    .with('OSTREL_AUTH', 'client_secret')
    .with('OSTREL_CLIENT_ID', 'billing')
    .with('OSTREL_CLIENT_SECRET', 's3cr3t');

function failure(run: () => unknown): ConfigError {
  try {
    run();
  } catch (error) {
    return error as ConfigError;
  }
  throw new Error('nothing was refused');
}

const SIGNING_JWK = JSON.stringify(
  generateKeyPairSync('ed25519').privateKey.export({ format: 'jwk' }),
);
const signingEnvironment = (): FakeEnvironment =>
  new FakeEnvironment()
    .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
    .with('OSTREL_AUTH', 'private_key_jwt')
    .with('OSTREL_CLIENT_ID', 'partner-gateway');

describe('the endpoint', () => {
  it('comes from the environment', () => {
    expect(withASecret().resolve().endpoint.href).toBe('http://ostrel.ostrel.svc:7700/');
  });

  it('is replaced by the one given in code', () => {
    const config = withASecret().resolve({
      endpoint: Endpoint.parse('https://chosen.acme.com:8443'),
    });
    expect(config.endpoint.href).toBe('https://chosen.acme.com:8443/');
  });

  it('is required', () => {
    const environment = new FakeEnvironment().with('OSTREL_AUTH', 'client_secret');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError('`OSTREL_ENDPOINT` is required and names the gateway a caller reaches'),
    );
  });

  it('is rejected when set to nothing', () => {
    expect(failure(() => withASecret().with('OSTREL_ENDPOINT', '').resolve())).toEqual(
      new ConfigError('`OSTREL_ENDPOINT` is set to nothing'),
    );
  });

  it('is rejected without a scheme', () => {
    expect(
      failure(() => withASecret().with('OSTREL_ENDPOINT', 'ostrel.ostrel.svc:7700').resolve()),
    ).toEqual(
      new ConfigError(
        '`OSTREL_ENDPOINT` is no endpoint: an endpoint must name the scheme `http` or `https`',
      ),
    );
  });

  it('is rejected for a scheme that is not http', () => {
    expect(
      failure(() =>
        withASecret().with('OSTREL_ENDPOINT', 'grpc://ostrel.ostrel.svc:7700').resolve(),
      ),
    ).toEqual(
      new ConfigError(
        '`OSTREL_ENDPOINT` is no endpoint: `grpc` is no endpoint scheme; use `http` or `https`',
      ),
    );
  });

  it('is rejected without a host', () => {
    expect(failure(() => withASecret().with('OSTREL_ENDPOINT', 'http://:7700').resolve())).toEqual(
      new ConfigError('`OSTREL_ENDPOINT` is no endpoint: an endpoint must name a host'),
    );
  });

  it('is rejected when it is no uri', () => {
    expect(() => Endpoint.parse('http://ostrel ostrel.svc')).toThrow(
      new EndpointError('an endpoint is no uri'),
    );
  });

  it('is rejected when it is nothing', () => {
    expect(() => Endpoint.parse('')).toThrow(new EndpointError('an endpoint is empty'));
  });

  it('is the one whose certificate is verified when it is https', () => {
    expect(Endpoint.parse('https://acme.example.com').isTls).toBe(true);
    expect(Endpoint.parse('http://acme.example.com').isTls).toBe(false);
  });

  it('reads back its host, its port by the scheme default, and its text', () => {
    const plain = Endpoint.parse('http://ostrel.ostrel.svc:7700');
    expect([plain.host, plain.port, plain.toString()]).toEqual([
      'ostrel.ostrel.svc',
      7700,
      'http://ostrel.ostrel.svc:7700/',
    ]);
    expect(Endpoint.parse('http://acme.example.com').port).toBe(80);
    expect(Endpoint.parse('https://acme.example.com').port).toBe(443);
  });

  it('keeps an IPv6 host without its brackets', () => {
    expect(Endpoint.parse('http://[::1]:7700').host).toBe('::1');
  });
});

describe('the token endpoint', () => {
  it('defaults to the endpoint serving it', () => {
    expect(withASecret().resolve().tokenEndpoint.href).toBe(
      'http://ostrel.ostrel.svc:7700/oauth2/token',
    );
  });

  it('keeps the path of an endpoint that has one', () => {
    const config = withASecret()
      .with('OSTREL_ENDPOINT', 'https://acme.example.com/ostrel/')
      .resolve();
    expect(config.tokenEndpoint.href).toBe('https://acme.example.com/ostrel/oauth2/token');
  });

  it('is replaced by the one of the environment', () => {
    const config = withASecret()
      .with('OSTREL_TOKEN_ENDPOINT', 'https://tokens.acme.com/issue')
      .resolve();
    expect(config.tokenEndpoint.href).toBe('https://tokens.acme.com/issue');
  });

  it('is replaced by the one given in code over the environment', () => {
    const config = withASecret()
      .with('OSTREL_TOKEN_ENDPOINT', 'https://env.acme.com/issue')
      .resolve({ tokenEndpoint: Endpoint.parse('https://code.acme.com/issue') });
    expect(config.tokenEndpoint.href).toBe('https://code.acme.com/issue');
  });

  it('is rejected when the environment gives one that is no endpoint', () => {
    expect(failure(() => withASecret().with('OSTREL_TOKEN_ENDPOINT', 'tokens').resolve())).toEqual(
      new ConfigError(
        '`OSTREL_TOKEN_ENDPOINT` is no endpoint: an endpoint must name the scheme `http` or `https`',
      ),
    );
  });
});

describe('federation', () => {
  it('is the method of a client whose assertion is projected', () => {
    const environment = new FakeEnvironment()
      .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
      .holding('/var/run/secrets/ostrel/token', 'jwt');
    expect(environment.resolve().credentials).toEqual({
      method: 'federation',
      assertionFile: '/var/run/secrets/ostrel/token',
      clientId: undefined,
    });
  });

  it('takes the assertion file of the environment over the projected default', () => {
    const environment = new FakeEnvironment()
      .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
      .with('OSTREL_CLIENT_ASSERTION_FILE', '/secrets/assertion')
      .holding('/secrets/assertion', 'jwt');
    expect(environment.resolve().credentials).toEqual({
      method: 'federation',
      assertionFile: '/secrets/assertion',
      clientId: undefined,
    });
  });

  it('needs no assertion yet when it is named', () => {
    const environment = new FakeEnvironment()
      .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
      .with('OSTREL_AUTH', 'federation');
    expect(environment.resolve().credentials).toEqual({
      method: 'federation',
      assertionFile: '/var/run/secrets/ostrel/token',
      clientId: undefined,
    });
  });

  it('may name the client id', () => {
    const environment = new FakeEnvironment()
      .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
      .with('OSTREL_AUTH', 'federation')
      .with('OSTREL_CLIENT_ID', 'legacy-batch');
    const credentials = environment.resolve().credentials;
    expect(credentials.method === 'federation' && credentials.clientId?.value).toBe('legacy-batch');
  });

  it('is refused for a client with neither a method nor a projected assertion', () => {
    const environment = new FakeEnvironment().with(
      'OSTREL_ENDPOINT',
      'http://ostrel.ostrel.svc:7700',
    );
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError(
        'no client authentication method: set `OSTREL_AUTH`, or project a client assertion into `/var/run/secrets/ostrel/token`',
      ),
    );
  });

  it('names the assertion file of the environment in that refusal', () => {
    const environment = new FakeEnvironment()
      .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
      .with('OSTREL_CLIENT_ASSERTION_FILE', '/secrets/assertion');
    expect(failure(() => environment.resolve()).message).toContain('`/secrets/assertion`');
  });
});

describe('a client secret', () => {
  it('comes with the client id it belongs to', () => {
    const credentials = withASecret().resolve().credentials;
    expect(
      credentials.method === 'client_secret' && [
        credentials.clientId.value,
        credentials.secret.expose(),
      ],
    ).toEqual(['billing', 's3cr3t']);
  });

  it('is refused without a client id', () => {
    const environment = withASecret();
    environment.vars.delete('OSTREL_CLIENT_ID');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError(
        '`client_secret` needs the id of the client it belongs to, in `OSTREL_CLIENT_ID`',
      ),
    );
  });

  it('is refused without a secret', () => {
    const environment = withASecret();
    environment.vars.delete('OSTREL_CLIENT_SECRET');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError("`client_secret` needs the client's secret, in `OSTREL_CLIENT_SECRET`"),
    );
  });

  it('given in code authenticates without an environment', () => {
    const config = resolve(
      {
        endpoint: Endpoint.parse('http://ostrel.ostrel.svc:7700'),
        auth: 'client_secret',
        clientId: ClientId.parse('billing'),
        clientSecret: ClientSecret.of('code-secret'),
      },
      new FakeEnvironment(),
    );
    expect(
      config.credentials.method === 'client_secret' && config.credentials.secret.expose(),
    ).toBe('code-secret');
  });

  it('is nothing to the client secret type', () => {
    expect(() => ClientSecret.of('')).toThrow(new ConfigError('a client secret is empty'));
  });

  it('never prints itself', () => {
    const secret = ClientSecret.of('s3cr3t');
    for (const printed of [
      String(secret),
      JSON.stringify(secret),
      JSON.stringify({ secret }),
      inspect(secret),
    ]) {
      expect(printed).not.toContain('s3cr3t');
    }
    expect(String(secret)).toBe('ClientSecret(<redacted>)');
  });

  it('is never printed by the credentials that carry it', () => {
    const printed = JSON.stringify(withASecret().resolve());
    expect(printed).not.toContain('s3cr3t');
  });
});

describe('a private key client', () => {
  it('reads its key from an environment variable', () => {
    const credentials = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY', SIGNING_JWK)
      .resolve().credentials;
    expect(
      credentials.method === 'private_key_jwt' &&
        credentials.key.equals(PrivateKey.fromJwk(SIGNING_JWK)),
    ).toBe(true);
  });

  it('reads its key from a file', () => {
    const credentials = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY_FILE', '/keys/signing.jwk')
      .holding('/keys/signing.jwk', SIGNING_JWK)
      .resolve().credentials;
    expect(
      credentials.method === 'private_key_jwt' &&
        credentials.key.equals(PrivateKey.fromJwk(SIGNING_JWK)),
    ).toBe(true);
  });

  it('takes a key given in code over the environment', () => {
    const own = JSON.stringify(generateKeyPairSync('ed25519').privateKey.export({ format: 'jwk' }));
    const credentials = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY', SIGNING_JWK)
      .resolve({ privateKey: PrivateKey.fromJwk(own) }).credentials;
    expect(
      credentials.method === 'private_key_jwt' && credentials.key.equals(PrivateKey.fromJwk(own)),
    ).toBe(true);
  });

  it('takes a key file given in code over the environment', () => {
    const own = JSON.stringify(generateKeyPairSync('ed25519').privateKey.export({ format: 'jwk' }));
    const credentials = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY', SIGNING_JWK)
      .holding('/code/key.jwk', own)
      .resolve({ privateKeyFile: '/code/key.jwk' }).credentials;
    expect(
      credentials.method === 'private_key_jwt' && credentials.key.equals(PrivateKey.fromJwk(own)),
    ).toBe(true);
  });

  it('names the key in its assertions by OSTREL_KEY_ID', () => {
    const credentials = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY', SIGNING_JWK)
      .with('OSTREL_KEY_ID', 'rotated-7')
      .resolve().credentials;
    expect(credentials.method === 'private_key_jwt' && credentials.key.keyId).toBe('rotated-7');
  });

  it('names the key by the key id given in code over the environment', () => {
    const credentials = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY', SIGNING_JWK)
      .with('OSTREL_KEY_ID', 'env')
      .resolve({ keyId: 'code' }).credentials;
    expect(credentials.method === 'private_key_jwt' && credentials.key.keyId).toBe('code');
  });

  it('is refused with no key', () => {
    expect(failure(() => signingEnvironment().resolve())).toEqual(
      new ConfigError(
        "`private_key_jwt` needs the client's private JWK, in `OSTREL_PRIVATE_KEY` or `OSTREL_PRIVATE_KEY_FILE`",
      ),
    );
  });

  it('is refused with a key in a variable and in a file', () => {
    const environment = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY', SIGNING_JWK)
      .with('OSTREL_PRIVATE_KEY_FILE', '/keys/signing.jwk');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError(
        '`OSTREL_PRIVATE_KEY` and `OSTREL_PRIVATE_KEY_FILE` are both set; set one of them',
      ),
    );
  });

  it('reports a key file that cannot be read with the file and the reason', () => {
    const environment = signingEnvironment().with('OSTREL_PRIVATE_KEY_FILE', '/keys/missing.jwk');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError('cannot read the private key from `/keys/missing.jwk`: ENOENT'),
    );
  });

  it('reports a key in a variable that is no JWK with the variable', () => {
    expect(
      failure(() => signingEnvironment().with('OSTREL_PRIVATE_KEY', 'nope').resolve()),
    ).toEqual(
      new ConfigError('the private key in `OSTREL_PRIVATE_KEY` is unusable: it is no JSON object'),
    );
  });

  it('reports a key in a file that is no JWK with the file', () => {
    const environment = signingEnvironment()
      .with('OSTREL_PRIVATE_KEY_FILE', '/keys/signing.jwk')
      .holding('/keys/signing.jwk', '{"kty":"oct"}');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError(
        'the private key in `/keys/signing.jwk` is unusable: its key type `oct` is not one the sdk signs with; use `OKP`, `EC` or `RSA`',
      ),
    );
  });

  it('reports a key given in code as a file that is no JWK with that file', () => {
    const environment = signingEnvironment().holding('/code/key.jwk', '[]');
    expect(failure(() => environment.resolve({ privateKeyFile: '/code/key.jwk' }))).toEqual(
      new ConfigError('the private key in `/code/key.jwk` is unusable: it is no JSON object'),
    );
  });

  it('is refused when its key variable is set to nothing', () => {
    expect(failure(() => signingEnvironment().with('OSTREL_PRIVATE_KEY', '').resolve())).toEqual(
      new ConfigError('`OSTREL_PRIVATE_KEY` is set to nothing'),
    );
  });

  it('needs the id of the client it belongs to', () => {
    const environment = signingEnvironment().with('OSTREL_PRIVATE_KEY', SIGNING_JWK);
    environment.vars.delete('OSTREL_CLIENT_ID');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError(
        '`private_key_jwt` needs the id of the client it belongs to, in `OSTREL_CLIENT_ID`',
      ),
    );
  });

  it('prints nothing of the key a configuration holds', () => {
    const config = signingEnvironment().with('OSTREL_PRIVATE_KEY', SIGNING_JWK).resolve();
    const printed =
      JSON.stringify(config) +
      String(config.credentials.method === 'private_key_jwt' && config.credentials.key);
    expect(printed).toContain('PrivateKey(<redacted>)');
    expect(printed).not.toContain((JSON.parse(SIGNING_JWK) as { d: string }).d);
  });

  it('keeps the key error kind', () => {
    expect(new PrivateKeyError('x')).toBeInstanceOf(Error);
  });
});

describe('the authentication method', () => {
  it('is refused when it names nothing the sdk knows', () => {
    const environment = new FakeEnvironment()
      .with('OSTREL_ENDPOINT', 'http://ostrel.ostrel.svc:7700')
      .with('OSTREL_AUTH', 'mtls');
    expect(failure(() => environment.resolve())).toEqual(
      new ConfigError(
        '`OSTREL_AUTH` is `mtls`, which is no client authentication method; use `federation`, `client_secret` or `private_key_jwt`',
      ),
    );
  });

  it('given in code wins over the environment', () => {
    const config = withASecret().with('OSTREL_AUTH', 'mtls').resolve({ auth: 'client_secret' });
    expect(config.credentials.method).toBe('client_secret');
  });
});

describe('the client id', () => {
  it('is refused when nothing', () => {
    expect(() => ClientId.parse('')).toThrow(new ConfigError('a client id is empty'));
  });

  it('is refused with whitespace in it', () => {
    expect(() => ClientId.parse('a b')).toThrow(new ConfigError('a client id contains whitespace'));
  });

  it('is refused from the environment with the variable named', () => {
    expect(failure(() => withASecret().with('OSTREL_CLIENT_ID', 'a b').resolve())).toEqual(
      new ConfigError('`OSTREL_CLIENT_ID` is no client id: a client id contains whitespace'),
    );
  });

  it('reads back the text it was parsed from', () => {
    expect(ClientId.parse('legacy-batch').value).toBe('legacy-batch');
    expect(ClientId.parse('legacy-batch').toString()).toBe('legacy-batch');
  });
});

describe('the certificate authority', () => {
  it('comes from the environment', () => {
    const config = withASecret().with('OSTREL_TLS_CA_FILE', '/etc/ssl/ostrel-ca.pem').resolve();
    expect(config.certificateAuthority).toBe('/etc/ssl/ostrel-ca.pem');
  });

  it('is the system roots when none is named', () => {
    expect(withASecret().resolve().certificateAuthority).toBeUndefined();
  });

  it('given in code wins over the environment', () => {
    const config = withASecret()
      .with('OSTREL_TLS_CA_FILE', '/env.pem')
      .resolve({ certificateAuthority: '/code.pem' });
    expect(config.certificateAuthority).toBe('/code.pem');
  });
});

describe('the bounds', () => {
  it('default when none are given', () => {
    expect(withASecret().resolve().bounds).toEqual(Bounds.DEFAULT);
  });

  it('given in code are kept', () => {
    const bounds = { ...Bounds.DEFAULT, connectMs: 1_000 };
    expect(withASecret().resolve({ bounds }).bounds).toEqual(bounds);
  });

  it('that cannot hold are refused when the configuration is resolved', () => {
    expect(() => withASecret().resolve({ bounds: { ...Bounds.DEFAULT, attemptMs: 0 } })).toThrow(
      'the attempt bound is nothing: a client would give up before it began',
    );
  });
});

describe('every setting of the environment', () => {
  it('loses to the one given in code', () => {
    const environment = withASecret()
      .with('OSTREL_CLIENT_ASSERTION_FILE', '/env/assertion')
      .with('OSTREL_TLS_CA_FILE', '/env.pem');
    const config = environment.resolve({
      endpoint: Endpoint.parse('https://chosen.acme.com:8443'),
      auth: 'federation',
      clientAssertionFile: '/chosen/assertion',
      clientId: ClientId.parse('chosen'),
      certificateAuthority: '/chosen.pem',
    });
    expect(config.endpoint.href).toBe('https://chosen.acme.com:8443/');
    expect(config.tokenEndpoint.href).toBe('https://chosen.acme.com:8443/oauth2/token');
    expect(config.credentials).toEqual({
      method: 'federation',
      assertionFile: '/chosen/assertion',
      clientId: ClientId.parse('chosen'),
    });
    expect(config.certificateAuthority).toBe('/chosen.pem');
  });
});

describe('the process environment', () => {
  it('reads the variables of this process', () => {
    expect(PROCESS_ENVIRONMENT.var('OSTREL_ENDPOINT_NEVER_SET')).toBeUndefined();
    expect(PROCESS_ENVIRONMENT.var('PATH')).toBe(process.env['PATH']);
  });

  it('reads the files of this process', () => {
    expect(PROCESS_ENVIRONMENT.fileExists(import.meta.filename)).toBe(true);
    expect(PROCESS_ENVIRONMENT.fileExists('/no/such/ostrel/file')).toBe(false);
    expect(PROCESS_ENVIRONMENT.readFile(import.meta.filename)).toContain('the process environment');
  });
});
