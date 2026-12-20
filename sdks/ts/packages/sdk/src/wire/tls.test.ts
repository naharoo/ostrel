import { createServer, type Server } from 'node:tls';
import type { AddressInfo } from 'node:net';

import { afterEach, describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { issueFor } from '../testing/certificate.js';
import { ScriptedPeer } from '../testing/scripted-peer.js';
import { Connection, ConnectFailed } from './connection.js';
import { encodeMessage } from './grpc.js';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

const issued = issueFor('127.0.0.1');

async function tlsPeer(): Promise<ScriptedPeer> {
  const peer = await ScriptedPeer.start({ tls: issued });
  cleanups.push(() => peer.stop());
  return peer;
}

describe('a connection over TLS', () => {
  it('carries a request to a node whose certificate the authority vouches for', async () => {
    const peer = await tlsPeer();
    const connection = await bounded(
      'the connection',
      Connection.open({
        host: '127.0.0.1',
        port: peer.port,
        tls: { authority: issued.certificate },
      }),
    );
    cleanups.push(() => {
      connection.close();
    });
    const stream = connection.request('/p.S/M', {});
    stream.write(encodeMessage(Uint8Array.from([1])));
    const arrived = await bounded('the stream', peer.nextStream());
    await bounded('the body', arrived.requestRead);
    arrived.respond(Buffer.alloc(0));
    stream.end();
    expect((await bounded('the close', stream.closed)).grpcStatus).toBe(0);
  });

  it('is refused when the certificate is none the authority vouches for', async () => {
    const peer = await tlsPeer();
    const other = issueFor('127.0.0.1');
    const failure = await Connection.open({
      host: '127.0.0.1',
      port: peer.port,
      tls: { authority: other.certificate },
    }).catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(ConnectFailed);
  });

  it('is refused when the certificate does not name the host dialled', async () => {
    const peer = await tlsPeer();
    const failure = await Connection.open({
      host: 'localhost',
      port: peer.port,
      tls: { authority: issued.certificate },
    }).catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(ConnectFailed);
  });

  it('is refused when the node does not speak h2', async () => {
    let server: Server | undefined;
    await new Promise<void>((resolve) => {
      server = createServer({ key: issued.key, cert: issued.certificate }, (socket) => {
        socket.on('error', () => undefined);
      });
      server.on('tlsClientError', () => undefined);
      server.listen(0, '127.0.0.1', resolve);
    });
    cleanups.push(() => {
      server?.close();
    });
    const port = (server?.address() as AddressInfo).port;
    const failure = await bounded(
      'the refusal',
      Connection.open({ host: '127.0.0.1', port, tls: { authority: issued.certificate } }).catch(
        (error: unknown) => error,
      ),
    );
    expect(failure).toEqual(
      new ConnectFailed('the node at 127.0.0.1:' + String(port) + ' does not speak h2'),
    );
  });

  it('is refused by a node that speaks no TLS, as a failed connection', async () => {
    const plain = await ScriptedPeer.start();
    cleanups.push(() => plain.stop());
    const failure = await bounded(
      'the refusal',
      Connection.open({
        host: '127.0.0.1',
        port: plain.port,
        tls: { authority: issued.certificate },
      }).catch((error: unknown) => error),
    );
    expect(failure).toBeInstanceOf(ConnectFailed);
  });
});
