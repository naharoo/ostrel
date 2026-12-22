import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { RawClient, rawHandlers, type RawServing } from './raw.js';
import { handlerSetOf } from './responder/handlers.js';
import { SDK_VERSION } from './runtime.js';
import { bounded } from './testing/bounded.js';
import { cleanAfterEach, rig } from './testing/gateway-rig.js';
import { CREATE, HASH, QUOTE, registered, welcome } from './testing/session-rig.js';
import {
  HelloSchema,
  RegisterSchema,
  SessionClientFrameSchema,
  SessionServerFrameSchema,
  type SessionClientFrame,
  type SessionServerFrame,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import type { PeerStream } from './testing/scripted-peer.js';

cleanAfterEach();

const DESCRIPTORS = Uint8Array.from([1, 2, 3]);

const servingOf = (op: string, shape: RawServing['shape'] = 'unary'): RawServing => ({
  op,
  shape,
  run: () => Promise.resolve({ kind: 'response', payload: new TextEncoder().encode(op) }),
});

async function clientFrame(stream: PeerStream): Promise<SessionClientFrame> {
  return fromBinary(SessionClientFrameSchema, await bounded('the frame', stream.nextRequest()));
}

const bytesOf = (frame: SessionServerFrame): Uint8Array =>
  toBinary(SessionServerFrameSchema, frame);

describe('the handlers a driver makes from raw servings', () => {
  it('serve the ops of the servings, in the order of Rust, each with the shape and the run it was given', () => {
    const set = handlerSetOf(
      rawHandlers(HASH, DESCRIPTORS, [
        servingOf(QUOTE),
        servingOf(CREATE),
        servingOf('acme.v1.Feed/Chat', 'channel'),
      ]),
    );
    expect(set.contentHash).toBe(HASH);
    expect(set.descriptorSet).toBe(DESCRIPTORS);
    expect(set.ops()).toEqual(['acme.v1.Feed/Chat', CREATE, QUOTE]);
    expect(set.handler('acme.v1.Feed/Chat')?.shape).toBe('channel');
    expect(set.handler(CREATE)?.shape).toBe('unary');
  });
});

describe('the responder of a raw client', () => {
  it('opens the Session of its gateway, registers the ops of its raw servings and is ready once the node holds them', async () => {
    const w = await rig();
    const serving = new RawClient(w.gateway).serve(
      rawHandlers(HASH, DESCRIPTORS, [servingOf(CREATE)]),
    );
    const ready = serving.group('billing').capacity(2).ready();
    const stop = new AbortController();
    const running = serving.runUntil(stop.signal);
    running.catch(() => undefined);
    const stream = await bounded('the session', w.peer.nextStream());
    expect(stream.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Session');
    expect((await clientFrame(stream)).frame).toEqual({
      case: 'hello',
      value: create(HelloSchema, {
        sdk: 'ostrel-ts',
        sdkVersion: SDK_VERSION,
        protocol: 'ostrel.gateway.v1',
        capabilities: ['drain_ack', 'progress', 'resume', 'streams'],
      }),
    });
    stream.open();
    stream.write(bytesOf(welcome()));
    expect((await clientFrame(stream)).frame).toEqual({
      case: 'register',
      value: create(RegisterSchema, {
        regRef: 'registration',
        descriptorHash: HASH,
        descriptorSet: Buffer.from([1, 2, 3]),
        group: 'billing',
        ops: [CREATE],
        capacity: 2,
      }),
    });
    stream.write(bytesOf(registered()));
    await bounded('the readiness', ready.wait());
    stop.abort();
    stream.finish(0);
    await bounded('the end', running);
  });
});
