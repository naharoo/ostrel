import { create } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import { Interruption } from './outcome.js';
import { RawArgumentError } from './raw-call.js';
import {
  RawCallHandle,
  RawClient,
  type RawAttachment,
  type RawCompletion,
  type RawStarted,
} from './raw.js';
import { bounded } from './testing/bounded.js';
import {
  CALL_ID,
  accepted,
  completed,
  decodeOf,
  encodeOf,
  ended,
  progress,
} from './testing/frames.js';
import { chainOf, ostrelFailure } from './testing/failures.js';
import { cleanAfterEach, rig, type Rig } from './testing/gateway-rig.js';
import { contextOf, inContext } from './testing/otel-context.js';
import type { PeerStream } from './testing/scripted-peer.js';
import { TokenError } from './token.js';
import {
  AttachClientFrameSchema,
  AttachHeaderSchema,
  CallState,
  CallStatusSchema,
  CancelRequestSchema,
  CancelResponseSchema,
  Executed,
  GetCallRequestSchema,
  InvokeClientFrameSchema,
  InvokeServerFrameSchema,
  OutcomeCode,
  RejectReason,
  TraceContextSchema,
  type CallHeader,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const OP = 'acme.orders.v1.Orders/Create';
const text = (value: string): Uint8Array => new TextEncoder().encode(value);

async function world(): Promise<Rig & { readonly client: RawClient }> {
  const rigged = await rig();
  return { ...rigged, client: new RawClient(rigged.gateway) };
}

async function stream(peer: Rig['peer']): Promise<PeerStream> {
  return bounded('the stream', peer.nextStream());
}

async function accepting(peer: Rig['peer'], frame = accepted()): Promise<PeerStream> {
  const arrived = await stream(peer);
  arrived.open();
  arrived.write(frame);
  return arrived;
}

function runningOf(started: RawStarted): RawCallHandle {
  if (!started.ok) {
    throw new Error('the call is not running');
  }
  return started.handle;
}

/** What Cancel answers: the status of the call, one level down in a CancelResponse. */
function cancelledOf(state: CallState): Uint8Array {
  return encodeOf(CancelResponseSchema, { status: { callId: CALL_ID, op: OP, state } });
}

async function resultOf(world_: Awaited<ReturnType<typeof world>>, frame: Uint8Array) {
  const starting = world_.client.start({ op: OP, payload: text('hello') });
  const arrived = await accepting(world_.peer);
  arrived.write(frame);
  return await bounded('the result', runningOf(await bounded('the start', starting)).result());
}

describe('a raw call that is started', () => {
  it('writes its header with the payload as it is and answers the handle once accepted', async () => {
    const w = await world();
    const starting = w.client.start({ op: OP, payload: text('hello'), timeoutMs: 2_000 });
    const arrived = await accepting(w.peer, accepted({ attached: true }));
    const frame = decodeOf(
      InvokeClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    const header = frame.frame.value as CallHeader;
    expect(header.op).toBe(OP);
    expect(header.timeout).toEqual(create(DurationSchema, { seconds: 2n }));
    expect(new TextDecoder().decode(header.payload)).toBe('hello');
    expect(runningOf(await bounded('the start', starting))).toMatchObject({
      callId: CALL_ID,
      attached: true,
      deprecated: false,
    });
  });

  it('is how it ended where the gateway ended it before accepting it', async () => {
    const w = await world();
    const starting = w.client.start({ op: OP });
    const arrived = await stream(w.peer);
    arrived.open();
    arrived.write(
      ended(OutcomeCode.THROTTLED, { executed: WireExecuted.NO, retryAfter: { seconds: 2n } }),
    );
    expect(await bounded('the start', starting)).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'THROTTLED', executed: 'no', retryAfterMs: 2_000 }),
    });
  });

  it('is refused as rejected, nothing run and nothing written, where the client has no token', async () => {
    const w = await world();
    w.tokens.failure = TokenError.unreachable('down');
    expect(await bounded('the start', w.client.start({ op: OP }))).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'REJECTED',
        rejectReason: 'UNAUTHENTICATED',
        executed: 'no',
        detail: chainOf(Interruption.unauthenticated(TokenError.unreachable('down'))),
        interruption: { kind: 'unauthenticated', cause: undefined },
      }),
    });
    expect(w.peer.streamsReceived).toBe(0);
  });

  it('is refused as an argument, with nothing sent, where the op does not parse', async () => {
    const w = await world();
    await expect(w.client.start({ op: 'nope' })).rejects.toThrow(
      new RawArgumentError('`nope` is no op'),
    );
    expect(w.peer.streamsReceived).toBe(0);
  });

  it('answers the response as the bytes of its payload', async () => {
    const w = await world();
    expect(await resultOf(w, completed(text('done')))).toEqual<RawCompletion>({
      kind: 'response',
      payload: text('done'),
    });
  });

  it('answers a declared error as the responder reported it', async () => {
    const w = await world();
    const frame = encodeOf(InvokeServerFrameSchema, {
      frame: {
        case: 'final',
        value: {
          outcome: {
            code: OutcomeCode.APP_ERROR,
            executed: Executed.YES,
            appError: { type: 'Sold', payload: text('p'), retryable: true, message: 'm' },
          },
        },
      },
    });
    expect(await resultOf(w, frame)).toEqual<RawCompletion>({
      kind: 'declared',
      type: 'Sold',
      payload: text('p'),
      retryable: true,
      message: 'm',
      executed: 'yes',
    });
  });

  it('answers a failure as the failure of the call', async () => {
    const w = await world();
    expect(
      await resultOf(w, ended(OutcomeCode.RESPONDER_FAILED, { executed: WireExecuted.UNKNOWN })),
    ).toEqual({
      kind: 'failed',
      failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'unknown' }),
    });
  });

  it('hands the progress of the responder to the observer of its result', async () => {
    const w = await world();
    const starting = w.client.start({ op: OP });
    const arrived = await accepting(w.peer);
    const handle = runningOf(await bounded('the start', starting));
    arrived.write(progress(40, 'half'));
    arrived.write(progress(undefined, 'more'));
    arrived.write(completed(text('x')));
    const seen: unknown[] = [];
    await bounded(
      'the result',
      handle.result((report) => {
        seen.push(report);
      }),
    );
    expect(seen).toEqual([
      { percent: 40, message: 'half' },
      { percent: undefined, message: 'more' },
    ]);
  });

  it('is cancelled by its handle, with the reason, and answers where it stands', async () => {
    const w = await world();
    const starting = w.client.start({ op: OP });
    await accepting(w.peer);
    const handle = runningOf(await bounded('the start', starting));
    const cancelling = handle.cancel('why');
    const arrived = await stream(w.peer);
    expect(
      decodeOf(CancelRequestSchema, await bounded('the request', arrived.nextRequest())),
    ).toEqual(
      create(CancelRequestSchema, { selector: { case: 'callId', value: CALL_ID }, reason: 'why' }),
    );
    arrived.open();
    arrived.write(cancelledOf(CallState.RUNNING));
    arrived.finish(0);
    expect(await bounded('the cancel', cancelling)).toEqual({
      callId: CALL_ID,
      op: OP,
      state: 'RUNNING',
      cancelRequested: false,
      completion: undefined,
    });
  });

  it('is detached by its handle, which leaves the call running', async () => {
    const w = await world();
    const starting = w.client.start({ op: OP });
    const arrived = await accepting(w.peer);
    const handle = runningOf(await bounded('the start', starting));
    const detaching = handle.detach();
    await bounded('the detach frame', arrived.nextRequest());
    await bounded('the half-close', arrived.nextRequest());
    arrived.finish(0);
    await bounded('the detach', detaching);
  });
});

describe('a raw call that is attached', () => {
  async function attaching(w: Awaited<ReturnType<typeof world>>, frame: Uint8Array) {
    const attached = w.client.attach(CALL_ID, { expectedOp: OP, timeoutMs: 5_000 });
    const arrived = await stream(w.peer);
    arrived.open();
    arrived.write(frame);
    const header = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect(header.frame.value).toEqual(
      create(AttachHeaderSchema, {
        callId: CALL_ID,
        expectedOp: OP,
        timeout: { seconds: 5n, nanos: 0 },
      }),
    );
    return await bounded('the attach', attached);
  }

  it('answers the handle of the call that is running', async () => {
    const w = await world();
    const attachment = await attaching(w, accepted({ attached: true }));
    expect(attachment).toEqual({
      ok: true,
      running: true,
      handle: expect.any(RawCallHandle) as RawCallHandle,
    });
    expect((attachment as Extract<RawAttachment, { running: true }>).handle.callId).toBe(CALL_ID);
  });

  it('answers how the call ended where it had ended already', async () => {
    const w = await world();
    expect(await attaching(w, completed(text('done')))).toEqual({
      ok: true,
      running: false,
      completion: { kind: 'response', payload: text('done') },
    });
  });

  it('answers how the call ended where the gateway refused the attach', async () => {
    const w = await world();
    const attached = w.client.attach(CALL_ID, {});
    const arrived = await stream(w.peer);
    arrived.open();
    arrived.write(
      ended(OutcomeCode.REJECTED, {
        executed: WireExecuted.NO,
        rejectReason: RejectReason.INVALID_ARGUMENT,
      }),
    );
    expect(await bounded('the attach', attached)).toEqual({
      ok: true,
      running: false,
      completion: {
        kind: 'failed',
        failure: ostrelFailure({
          code: 'REJECTED',
          rejectReason: 'INVALID_ARGUMENT',
          executed: 'no',
        }),
      },
    });
  });

  it('answers the failure of an attach that could not be made', async () => {
    const w = await world();
    w.tokens.failure = TokenError.unreachable('down');
    expect(await bounded('the attach', w.client.attach(CALL_ID, {}))).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'UNAVAILABLE',
        executed: 'unknown',
        detail: chainOf(Interruption.attachUnauthenticated(TokenError.unreachable('down'))),
        interruption: { kind: 'attach_unauthenticated', cause: undefined },
      }),
    });
  });

  it('is refused as an argument where the id is no call id or the timeout is none', async () => {
    const w = await world();
    await expect(w.client.attach('nope', {})).rejects.toThrow(
      new RawArgumentError('`nope` is no call id'),
    );
    await expect(w.client.attach(CALL_ID, { timeoutMs: 0 })).rejects.toThrow(
      new RawArgumentError(
        'the timeout of the call is not valid: a call timeout must be longer than no time at all',
      ),
    );
    expect(w.peer.streamsReceived).toBe(0);
  });
});

describe('what a raw client asks of the gateway about a call', () => {
  it('is its cancellation by id, answered with the snapshot', async () => {
    const w = await world();
    const cancelling = w.client.cancel(CALL_ID);
    const arrived = await stream(w.peer);
    arrived.open();
    arrived.write(cancelledOf(CallState.COMPLETED));
    arrived.finish(0);
    expect(await bounded('the cancel', cancelling)).toEqual({
      callId: CALL_ID,
      op: OP,
      state: 'COMPLETED',
      cancelRequested: false,
      completion: undefined,
    });
  });

  it('is its cancellation by the key of an op', async () => {
    const w = await world();
    const cancelling = w.client.cancelByKey(OP, 'k', 'why');
    const arrived = await stream(w.peer);
    expect(
      decodeOf(CancelRequestSchema, await bounded('the request', arrived.nextRequest())),
    ).toEqual(
      create(CancelRequestSchema, {
        selector: { case: 'key', value: { op: OP, idempotencyKey: 'k' } },
        reason: 'why',
      }),
    );
    arrived.open();
    arrived.write(cancelledOf(CallState.QUEUED));
    arrived.finish(0);
    expect(await bounded('the cancel', cancelling)).toEqual({
      callId: CALL_ID,
      op: OP,
      state: 'QUEUED',
      cancelRequested: false,
      completion: undefined,
    });
  });

  it('refuses a reason of more than 256 characters as an argument, with nothing sent', async () => {
    const w = await world();
    const reason = 'x'.repeat(257);
    const refusal = new RawArgumentError('a cancel reason has 257 characters, more than 256');
    await expect(w.client.cancel(CALL_ID, reason)).rejects.toThrow(refusal);
    await expect(w.client.cancelByKey(OP, 'k', reason)).rejects.toThrow(refusal);
    expect(w.peer.streamsReceived).toBe(0);
  });

  it('is its status, with the result where that is asked, and the completion the node returned', async () => {
    const w = await world();
    const reading = w.client.status(CALL_ID, true);
    const arrived = await stream(w.peer);
    expect(
      decodeOf(GetCallRequestSchema, await bounded('the request', arrived.nextRequest())),
    ).toEqual(create(GetCallRequestSchema, { callId: CALL_ID, includeResult: true }));
    arrived.open();
    arrived.write(
      encodeOf(CallStatusSchema, {
        callId: CALL_ID,
        op: OP,
        state: CallState.COMPLETED,
        cancelRequested: true,
        outcome: { code: OutcomeCode.OK, executed: Executed.YES },
        payload: text('r'),
      }),
    );
    arrived.finish(0);
    expect(await bounded('the status', reading)).toEqual({
      callId: CALL_ID,
      op: OP,
      state: 'COMPLETED',
      cancelRequested: true,
      completion: { kind: 'response', payload: text('r') },
    });
  });
});

describe('a raw call made inside a trace', () => {
  const IN = contextOf({
    span: {
      traceId: '4bf92f3577b34da6a3ce929d0e0e4736',
      spanId: '00f067aa0ba902b7',
      sampled: true,
      traceState: 'vendor=a',
    },
    baggage: [
      ['user', 'ana maria'],
      ['tier', 'gold'],
    ],
  });

  it('carries the trace and the baggage of its caller in its header', async () => {
    const w = await world();
    const starting = inContext(IN, () => w.client.start({ op: OP, payload: text('hello') }));
    const arrived = await accepting(w.peer);
    const frame = decodeOf(
      InvokeClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect((frame.frame.value as CallHeader).trace).toEqual({
      ...create(TraceContextSchema, {
        tracestate: 'vendor=a',
        baggage: 'tier=gold,user=ana%20maria',
      }),
      traceparent: expect.stringMatching(
        /^00-4bf92f3577b34da6a3ce929d0e0e4736-[0-9a-f]{16}-01$/,
      ) as string,
    });
    await bounded('the start', starting);
  });

  it('carries none where its caller is in none', async () => {
    const w = await world();
    const starting = w.client.start({ op: OP, payload: text('hello') });
    const arrived = await accepting(w.peer);
    const frame = decodeOf(
      InvokeClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect((frame.frame.value as CallHeader).trace).toBeUndefined();
    await bounded('the start', starting);
  });
});
