import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { accepted } from '../testing/frames.js';
import { cleanAfterEach, cleanups, rig } from '../testing/gateway-rig.js';
import { ScriptedPeer } from '../testing/scripted-peer.js';
import { CallHeaderSchema } from './gen/ostrel/gateway/v1/gateway_pb.js';
import { Connection } from './connection.js';
import { FrameKind } from './frame-tap.js';
import { encodeMessage } from './grpc.js';

cleanAfterEach();

const OVERSIZED = 40_000;

describe('a request whose HEADERS span CONTINUATION frames', () => {
  it('reaches the peer whole, as one HEADERS frame and the CONTINUATION frames that finish it', async () => {
    const peer = await ScriptedPeer.start();
    cleanups.push(() => peer.stop());
    const connection = await Connection.open({ host: '127.0.0.1', port: peer.port });
    cleanups.push(() => {
      connection.close();
    });
    const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {
      authorization: `Bearer ${'t'.repeat(OVERSIZED)}`,
    });

    const arrived = await bounded('the stream', peer.nextStream());

    expect(arrived.headers.authorization).toBe(`Bearer ${'t'.repeat(OVERSIZED)}`);
    const frames = connection.frames.framesOf(wire.id, 'outbound');
    expect(frames[0]).toBe(FrameKind.HEADERS);
    expect(
      frames.slice(1).filter((kind) => kind === FrameKind.CONTINUATION).length,
    ).toBeGreaterThan(0);
    expect(connection.frames.wroteHeaders(wire.id)).toBe(true);
  });

  it('opens a call stream that reads what the node answers, through the gateway', async () => {
    const w = await rig();
    w.tokens.held = 't'.repeat(OVERSIZED);
    const opening = w.gateway.invoke(
      create(CallHeaderSchema, { op: 'acme.orders.v1.Orders/Create' }),
      'result',
    );

    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.open();
    arrived.write(accepted());
    const { stream } = await bounded('the stream to open', opening);

    expect(arrived.headers.authorization).toBe(`Bearer ${'t'.repeat(OVERSIZED)}`);
    expect((await bounded('the frame', stream.next())).frame.case).toBe('accepted');
  });
});

describe('a response whose HEADERS span CONTINUATION frames', () => {
  it('is read whole: its status, and the messages after it', async () => {
    const peer = await ScriptedPeer.start();
    cleanups.push(() => peer.stop());
    const connection = await Connection.open({ host: '127.0.0.1', port: peer.port });
    cleanups.push(() => {
      connection.close();
    });
    const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {});
    const arrived = await bounded('the stream', peer.nextStream());

    wire.end();
    arrived.open({ 'x-padding': 'p'.repeat(OVERSIZED) });
    arrived.write(accepted());
    arrived.finish(0);

    const head = await bounded('the head', wire.responded);
    expect(head).toEqual({ grpcStatus: undefined, grpcMessage: undefined, httpStatus: 200 });
    const chunks: Buffer[] = [];
    for await (const chunk of wire.chunks()) {
      chunks.push(chunk);
    }
    expect(Array.from(Buffer.concat(chunks))).toEqual(Array.from(encodeMessage(accepted())));
    expect(await bounded('the closure', wire.closed)).toEqual({
      neverWritten: false,
      remoteReset: false,
      resetCode: 0,
      grpcStatus: 0,
      grpcMessage: undefined,
      httpStatus: 200,
    });
    const frames = connection.frames.framesOf(wire.id, 'inbound');
    expect(frames[0]).toBe(FrameKind.HEADERS);
    expect(frames).toContain(FrameKind.CONTINUATION);
  });
});

describe('the frames of a connection that arrive in one chunk', () => {
  it('are told apart by the chunk they came in, which is how a coalesced answer is proven', async () => {
    const peer = await ScriptedPeer.start();
    cleanups.push(() => peer.stop());
    const connection = await Connection.open({ host: '127.0.0.1', port: peer.port });
    cleanups.push(() => {
      connection.close();
    });
    const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {});
    const arrived = await bounded('the stream', peer.nextStream());

    arrived.answerAtOnce([accepted()], 14, 'draining');
    wire.discard();
    await bounded('the closure', wire.closed);

    const batches = connection.frames.inboundBatches(wire.id);
    expect(batches).toContainEqual([FrameKind.HEADERS, FrameKind.DATA, FrameKind.HEADERS]);
  });
});
