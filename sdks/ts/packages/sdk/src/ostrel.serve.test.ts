import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { Ostrel } from './ostrel.js';
import { ServeError } from './responder/serve-error.js';
import { SDK_VERSION } from './runtime.js';
import { bounded } from './testing/bounded.js';
import { cleanAfterEach, rig } from './testing/gateway-rig.js';
import { CANCEL, CREATE, HASH, handlersOf, registered, welcome } from './testing/session-rig.js';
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

const behaviour = { run: () => Promise.reject(new Error('no invocation is sent in these tests')) };

async function clientFrame(stream: PeerStream): Promise<SessionClientFrame> {
  return fromBinary(SessionClientFrameSchema, await bounded('the frame', stream.nextRequest()));
}

const bytesOf = (frame: SessionServerFrame): Uint8Array =>
  toBinary(SessionServerFrameSchema, frame);

describe('the responder an Ostrel serves handlers with', () => {
  it('opens the Session of its gateway with the Hello of this sdk, registers what it serves and is ready once the node holds it', async () => {
    const w = await rig();
    const serving = new Ostrel(w.gateway).serve(handlersOf(behaviour, CREATE, CANCEL));
    const ready = serving.group('billing').capacity(2).ready();
    const stop = new AbortController();
    const running = serving.runUntil(stop.signal);
    running.catch(() => undefined);
    const stream = await bounded('the session', w.peer.nextStream());
    expect(stream.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Session');
    expect(stream.headers.authorization).toBe('Bearer token-1');
    expect(stream.headers['ostrel-sdk']).toBe('ostrel-ts/0.1.0');
    expect(stream.headers['ostrel-capabilities']).toBe('drain_ack,progress,resume,streams');
    const hello = await clientFrame(stream);
    expect(hello.frame).toEqual({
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
    const register = await clientFrame(stream);
    expect(register.frame).toEqual({
      case: 'register',
      value: create(RegisterSchema, {
        regRef: 'registration',
        group: 'billing',
        descriptorHash: HASH,
        descriptorSet: Buffer.from([1, 2, 3]),
        capacity: 2,
        ops: [CANCEL, CREATE],
      }),
    });
    stream.write(bytesOf(registered()));
    await bounded('the readiness', ready.wait());
    stream.finish(7, 'not for you');
    const ended = await bounded(
      'the end',
      running.then(
        () => undefined,
        (error: unknown) => error,
      ),
    );
    expect(ended).toEqual(ServeError.refused('PERMISSION_DENIED', 'not for you'));
  });
});
