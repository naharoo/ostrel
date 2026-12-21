import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export interface Issued {
  readonly key: string;
  readonly certificate: string;
}

/** A self-signed certificate for `address`, which is also its own authority. Needs the `openssl` binary. */
export function issueFor(address: string): Issued {
  const directory = mkdtempSync(join(tmpdir(), 'ostrel-ts-cert-'));
  try {
    const key = join(directory, 'key.pem');
    const certificate = join(directory, 'cert.pem');
    const kind = /^[\d.]+$|:/.test(address) ? 'IP' : 'DNS';
    execFileSync(
      'openssl',
      [
        ...['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes'],
        ...['-keyout', key, '-out', certificate, '-days', '2', '-subj', '/CN=ostrel-test'],
        ...['-addext', `subjectAltName=${kind}:${address}`],
      ],
      { stdio: 'ignore' },
    );
    return { key: readFileSync(key, 'utf8'), certificate: readFileSync(certificate, 'utf8') };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}
