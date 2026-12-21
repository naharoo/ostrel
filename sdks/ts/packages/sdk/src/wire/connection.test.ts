import net from 'node:net';

import { afterEach, describe, expect, it } from 'vitest';

import { deferred } from '../deferred.js';
import { bounded } from '../testing/bounded.js';
import { FrameRecorder } from '../testing/frame-recorder.js';
import { ScriptedPeer } from '../testing/scripted-peer.js';
import { FrameTap } from './frame-tap.js';
import { encodeMessage } from './grpc.js';
import {
  Connection,
  ConnectFailed,
  ConnectionUnavailable,
  decodeGrpcMessage,
  type StreamClosure,
  type WireStream,
} from './connection.js';

const PATH = '/ostrel.gateway.v1.Gateway/Invoke';
const REFUSED_STREAM = 7;
const INTERNAL_ERROR = 2;
const CANCEL = 8;

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    await cleanup();
  }
});

async function startPeer(options: { maxConcurrentStreams?: number } = {}): Promise<ScriptedPeer> {
  const peer = await ScriptedPeer.start(options);
  cleanups.push(() => peer.stop());
  return peer;
}

async function openTo(peer: ScriptedPeer): Promise<Connection> {
  const connection = await bounded(
    'the connection to open',
    Connection.open({ host: '127.0.0.1', port: peer.port }),
  );
  cleanups.push(() => {
    connection.close();
  });
  return connection;
}

function send(connection: Connection): WireStream {
  const stream = connection.request(PATH, { 'ostrel-sdk': 'ostrel-ts/0.1.0' });
  stream.write(encodeMessage(Uint8Array.from([1])));
  stream.end();
  return stream;
}

function closing(stream: WireStream): Promise<StreamClosure> {
  return bounded('the stream to close', stream.closed);
}

/**
 * A port nothing listens on, by construction and not by chance: it lies below the ephemeral range, so no
 * `listen(0)` is ever given it, and no test of this repository binds a port by number. A port that is taken
 * and released instead is one a test file running beside this one can take in between.
 */
const NOBODY_LISTENS = 1;

describe('a connection that could not be made', () => {
  it('fails as ConnectFailed when nothing listens at the address', async () => {
    const port = NOBODY_LISTENS;
    const failure = await Connection.open({ host: '127.0.0.1', port }).catch(
      (error: unknown) => error,
    );
    expect(failure).toBeInstanceOf(ConnectFailed);
    expect((failure as ConnectFailed).message).toBe(
      `the node at 127.0.0.1:${String(port)} could not be reached`,
    );
    expect(((failure as ConnectFailed).cause as NodeJS.ErrnoException).code).toBe('ECONNREFUSED');
  });

  it('fails as ConnectFailed when the peer closes the socket before the HTTP/2 handshake', async () => {
    const accepted = deferred();
    const server = net.createServer((socket) => {
      socket.destroy();
      accepted.resolve();
    });
    await new Promise<void>((resolve) => {
      server.listen(0, '127.0.0.1', resolve);
    });
    cleanups.push(() => {
      server.close();
    });
    const { port } = server.address() as net.AddressInfo;
    const failure = await Connection.open({ host: '127.0.0.1', port }).catch(
      (error: unknown) => error,
    );
    await bounded('the peer to have accepted', accepted.promise);
    expect(failure).toBeInstanceOf(ConnectFailed);
    expect((failure as ConnectFailed).message).toBe(
      `the HTTP/2 handshake with 127.0.0.1:${String(port)} failed`,
    );
  });

  it('fails as ConnectFailed when the caller gives up on a peer that accepted and said nothing', async () => {
    const accepted = deferred();
    const held: net.Socket[] = [];
    const server = net.createServer((socket) => {
      held.push(socket);
      socket.on('data', () => {
        accepted.resolve();
      });
    });
    await new Promise<void>((resolve) => {
      server.listen(0, '127.0.0.1', resolve);
    });
    cleanups.push(() => {
      for (const socket of held) {
        socket.destroy();
      }
      server.close();
    });
    const { port } = server.address() as net.AddressInfo;
    const giveUp = new AbortController();
    const opening = Connection.open({ host: '127.0.0.1', port, signal: giveUp.signal }).catch(
      (error: unknown) => error,
    );
    await bounded('the peer to have accepted', accepted.promise);
    giveUp.abort();
    const failure = await bounded('the open to fail', opening);
    expect(failure).toBeInstanceOf(ConnectFailed);
    expect((failure as ConnectFailed).message).toBe(
      `the connection to 127.0.0.1:${String(port)} was given up`,
    );
  });
});

describe('a connection that was given up or broken', () => {
  it('fails as ConnectFailed without dialling when the caller had already given up', async () => {
    const peer = await startPeer();
    const failure = await Connection.open({
      host: '127.0.0.1',
      port: peer.port,
      signal: AbortSignal.abort(),
    }).catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(ConnectFailed);
    expect((failure as ConnectFailed).message).toBe(
      `the connection to 127.0.0.1:${String(peer.port)} was given up`,
    );
  });

  it('proves nothing for a request in flight when the peer sends a frame that cannot be read', async () => {
    const settings = Buffer.from([0, 0, 0, 4, 0, 0, 0, 0, 0]);
    const reset = Buffer.from([0, 0, 2, 3, 0, 0, 0, 0, 1, 0, 0]);
    const read = deferred();
    const sockets: net.Socket[] = [];
    const server = net.createServer((socket) => {
      sockets.push(socket);
      socket.on('error', () => undefined);
      socket.write(settings);
      const requests = new FrameTap();
      socket.on('data', (chunk) => {
        requests.feedOutbound(chunk);
        if (requests.wroteHeaders(1)) {
          read.resolve();
        }
      });
    });
    await new Promise<void>((resolve) => {
      server.listen(0, '127.0.0.1', resolve);
    });
    cleanups.push(() => {
      for (const socket of sockets) {
        socket.destroy();
      }
      server.close();
    });
    const { port } = server.address() as net.AddressInfo;
    const connection = await bounded(
      'the connection to open',
      Connection.open({ host: '127.0.0.1', port }),
    );
    const stream = send(connection);
    await bounded('the peer to read the request', read.promise);
    sockets[0]?.write(reset);
    const closure = await closing(stream);
    expect(closure.neverWritten).toBe(false);
    expect(closure.remoteReset).toBe(false);
  });
});

describe('a connection the peer ended', () => {
  it.each([
    ['closes its side', (socket: net.Socket): void => void socket.end()],
    ['resets the socket', (socket: net.Socket): void => void socket.resetAndDestroy()],
  ])(
    'proves nothing for a request in flight when the peer %s after reading it',
    async (_how, end) => {
      const settings = Buffer.from([0, 0, 0, 4, 0, 0, 0, 0, 0]);
      const read = deferred();
      const connected = deferred<net.Socket>();
      const sockets: net.Socket[] = [];
      const server = net.createServer((socket) => {
        sockets.push(socket);
        connected.resolve(socket);
        socket.on('error', () => undefined);
        socket.write(settings);
        const requests = new FrameTap();
        socket.on('data', (chunk) => {
          requests.feedOutbound(chunk);
          if (requests.wroteHeaders(1)) {
            read.resolve();
          }
        });
      });
      await new Promise<void>((resolve) => {
        server.listen(0, '127.0.0.1', resolve);
      });
      cleanups.push(() => {
        for (const socket of sockets) {
          socket.destroy();
        }
        server.close();
      });
      const { port } = server.address() as net.AddressInfo;
      const connection = await bounded(
        'the connection to open',
        Connection.open({ host: '127.0.0.1', port }),
      );
      const stream = send(connection);
      await bounded('the peer to read the request', read.promise);
      end(await connected.promise);
      expect((await closing(stream)).neverWritten).toBe(false);
    },
  );
});

describe('a request the connection closed before it had a stream', () => {
  it('is never written when the connection is closed straight after the request was made', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    connection.close();
    expect(await closing(stream)).toEqual({
      neverWritten: true,
      remoteReset: false,
      resetCode: 0,
      grpcStatus: undefined,
      grpcMessage: undefined,
      httpStatus: undefined,
    });
    expect(peer.streamsReceived).toBe(0);
  });
});

describe('a request the peer refused', () => {
  it('is never written when the peer reset the stream REFUSED_STREAM after it read the request', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    await bounded('the peer to read the request', arrived.requestRead);
    arrived.refuse();
    expect(await closing(stream)).toEqual({
      neverWritten: true,
      remoteReset: true,
      resetCode: REFUSED_STREAM,
      grpcStatus: undefined,
      grpcMessage: undefined,
      httpStatus: undefined,
    });
  });

  it('proves nothing when the peer reset the stream for any other reason after it read the request', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    await bounded('the peer to read the request', arrived.requestRead);
    arrived.reset(INTERNAL_ERROR);
    expect(await closing(stream)).toEqual({
      neverWritten: false,
      remoteReset: true,
      resetCode: INTERNAL_ERROR,
      grpcStatus: undefined,
      grpcMessage: undefined,
      httpStatus: undefined,
    });
  });
});

describe('a request the caller gave up', () => {
  it.each([
    ['with nothing more to write', false],
    ['with a message still to write', true],
  ])('is reset CANCEL with no END_STREAM before it, %s', async (_when, pending) => {
    const peer = await startPeer();
    const recorder = await FrameRecorder.start(peer.port);
    cleanups.push(() => recorder.stop());
    const connection = await bounded(
      'the connection to open',
      Connection.open({ host: '127.0.0.1', port: recorder.port }),
    );
    cleanups.push(() => {
      connection.close();
    });
    const stream = connection.request(PATH, {});
    stream.write(encodeMessage(Uint8Array.from([1])));
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    await bounded('the peer to read the request', arrived.requestRead);
    if (pending) {
      stream.write(encodeMessage(Uint8Array.from([2])));
    }
    stream.cancel();
    expect(await bounded('the peer to see it close', arrived.closed)).toEqual({ rstCode: 8 });
    const sent = recorder.firstStream();
    expect(sent.at(-1)).toBe('RST:8');
    expect(sent.filter((frame) => frame.endsWith('+END'))).toEqual([]);
  });
});

describe('a connection lost under a request', () => {
  it('proves nothing when the peer read the request and then dropped the connection', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    await bounded('the peer to read the request', arrived.requestRead);
    peer.dropConnection();
    expect(await closing(stream)).toEqual({
      neverWritten: false,
      remoteReset: false,
      resetCode: CANCEL,
      grpcStatus: undefined,
      grpcMessage: undefined,
      httpStatus: undefined,
    });
  });

  it('proves nothing when a GOAWAY that processed no stream came before the connection was dropped', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    await bounded('the peer to read the request', arrived.requestRead);
    peer.goAway(0);
    await bounded('the GOAWAY to arrive', connection.whenGoingAway());
    peer.dropConnection();
    expect(await closing(stream)).toEqual({
      neverWritten: false,
      remoteReset: false,
      resetCode: CANCEL,
      grpcStatus: undefined,
      grpcMessage: undefined,
      httpStatus: undefined,
    });
  });

  /**
   * The cut a node makes when it simply goes away: the link ends, nothing is reset. It reaches an HTTP/2 client
   * by a different path from a reset — as an end of the socket's reading side rather than as an error — and on
   * Node below 22.16 that path reached a session whose socket is the frame tap's wrapping duplex **not at all**,
   * so a caller waited for an answer that could never come and a responder never reconnected. Every other test
   * of a lost connection here cuts by destroying the peer's session, which resets, and so passes over the one
   * shape that cannot show it. This test can only fail below 22.16, which is the floor the gates run.
   */
  it('proves nothing when the peer hung the connection up without resetting anything', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    await bounded('the peer to read the request', arrived.requestRead);
    peer.hangUp();
    expect((await closing(stream)).neverWritten).toBe(false);
    expect(connection.isUsable).toBe(false);
  });

  it('is never written for a request still waiting for a stream slot when the connection is lost', async () => {
    const peer = await startPeer({ maxConcurrentStreams: 1 });
    const connection = await openTo(peer);
    const held = send(connection);
    const heldAtPeer = await bounded('the first stream to arrive', peer.nextStream());
    await bounded('the peer to read the first request', heldAtPeer.requestRead);
    const waiting = send(connection);
    peer.dropConnection();
    expect(await closing(waiting)).toEqual({
      neverWritten: true,
      remoteReset: false,
      resetCode: CANCEL,
      grpcStatus: undefined,
      grpcMessage: undefined,
      httpStatus: undefined,
    });
    expect((await closing(held)).neverWritten).toBe(false);
    expect(peer.streamsReceived).toBe(1);
  });
});

describe('a connection the peer is leaving', () => {
  it('lets a request in flight finish, opens no second connection and refuses the next request unwritten', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    await bounded('the peer to read the request', arrived.requestRead);
    peer.goAway(arrived.id);
    await bounded('the GOAWAY to arrive', connection.whenGoingAway());
    expect(() => connection.request(PATH, {})).toThrow(
      new ConnectionUnavailable('the connection is going away'),
    );
    arrived.respond(Buffer.from('answer'));
    const received: Buffer[] = [];
    for await (const chunk of stream.chunks()) {
      received.push(chunk);
    }
    expect(Buffer.concat(received).toString()).toBe('answer');
    expect(await closing(stream)).toEqual({
      neverWritten: false,
      remoteReset: false,
      resetCode: 0,
      grpcStatus: 0,
      grpcMessage: undefined,
      httpStatus: 200,
    });
    expect(peer.sessionsOpened).toBe(1);
  });

  it('tells the status and the decoded message a node trailed', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    arrived.respond(Buffer.alloc(0), { 'grpc-status': '14', 'grpc-message': 'draining%20now' });
    expect(await closing(stream)).toEqual({
      neverWritten: false,
      remoteReset: false,
      resetCode: 0,
      grpcStatus: 14,
      grpcMessage: 'draining now',
      httpStatus: 200,
    });
  });

  it('refuses a request on a connection that was closed', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    connection.close();
    expect(() => connection.request(PATH, {})).toThrow(
      new ConnectionUnavailable('the connection is closed'),
    );
  });
});

describe('a stream of a connection, written to, discarded and closed with it', () => {
  it('calls the callback of a write once the connection has taken the bytes', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = connection.request(PATH, {});
    const taken = deferred();
    stream.write(encodeMessage(Uint8Array.from([1])), taken.resolve);
    await bounded('the write to be taken', taken.promise);
    stream.cancel();
    await closing(stream);
  });

  it('closes a stream that has a body once its response is discarded unread', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const stream = send(connection);
    const arrived = await bounded('the stream to arrive', peer.nextStream());
    arrived.respond(Buffer.from('a body nobody reads'));
    await bounded('the head', stream.responded);
    stream.discard();
    expect(await closing(stream)).toEqual({
      neverWritten: false,
      remoteReset: false,
      resetCode: 0,
      grpcStatus: 0,
      grpcMessage: undefined,
      httpStatus: 200,
    });
  });

  it('closes every stream in flight where the connection is closed', async () => {
    const peer = await startPeer();
    const connection = await openTo(peer);
    const first = send(connection);
    const second = send(connection);
    await bounded('the first to arrive', peer.nextStream());
    await bounded('the second to arrive', peer.nextStream());
    connection.close();
    await closing(first);
    await closing(second);
  });
});

describe('the message of a status', () => {
  it('is percent-decoded', () => {
    expect(decodeGrpcMessage('not%20found%3A%20caf%C3%A9')).toBe('not found: café');
  });

  it('is kept as sent when it is no percent-encoding', () => {
    expect(decodeGrpcMessage('100%')).toBe('100%');
  });
});
