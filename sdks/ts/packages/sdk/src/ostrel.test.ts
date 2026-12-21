import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import { OstrelCallError } from './outcome.js';
import { Ostrel, type CallHandle } from './ostrel.js';
import { unaryOp } from './ops.js';
import type { CallDeps } from './call.js';
import type { CallOptions, DeclaredErrors, OpSpec } from './ops.js';
import { bounded } from './testing/bounded.js';
import { ostrelFailure, refusedFor, unreadable } from './testing/failures.js';
import {
  CALL_ID,
  accepted,
  completed,
  decodeOf,
  ended,
  progress,
  serverFrame,
} from './testing/frames.js';
import { cleanAfterEach, rig, type Rig } from './testing/gateway-rig.js';
import { contextOf, inContext, type RemoteTrace } from './testing/otel-context.js';
import { waits } from './time.js';
import type { PeerStream } from './testing/scripted-peer.js';
import {
  AttachClientFrameSchema,
  AttachHeaderSchema,
  CallStatusSchema,
  CancelResponseSchema,
  Executed,
  GetCallRequestSchema,
  InvokeClientFrameSchema,
  OutcomeCode,
  CallState,
  type CallStatus,
  type GetCallRequest,
  TraceContextSchema,
  type TraceContext,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

interface Declared {
  readonly type: 'Gone';
  readonly error: GetCallRequest;
}

const ERRORS: DeclaredErrors<Declared> = {
  decode(typeName, payload) {
    return typeName === 'acme.Gone'
      ? { type: 'Gone', error: fromBinary(GetCallRequestSchema, payload) }
      : undefined;
  },
  encode: (error) => ({
    typeName: 'acme.Gone',
    payload: toBinary(GetCallRequestSchema, error.error),
  }),
};

const ID = 'acme.orders.v1.Orders/Create';
const GONE: Declared = { type: 'Gone', error: create(GetCallRequestSchema, { callId: 'x' }) };
const deps: CallDeps = { generateKey: () => 'key-1', generateRequestId: () => 'request-1' };

function opOf(change: Partial<OpSpec<GetCallRequest, CallStatus, Declared>> = {}) {
  return unaryOp<GetCallRequest, CallStatus, Declared>({
    id: ID,
    contentHash: 'sha256:abc',
    requestType: 'ostrel.gateway.v1.GetCallRequest',
    request: GetCallRequestSchema,
    response: CallStatusSchema,
    errors: ERRORS,
    ...change,
  });
}

const request = create(GetCallRequestSchema, { callId: CALL_ID });
const status = create(CallStatusSchema, { callId: CALL_ID, op: ID, state: CallState.RUNNING });
const statusBytes = toBinary(CallStatusSchema, status);

/** What Cancel answers: the status of the call, one level down in a CancelResponse. */
function cancelAnswer(state: CallState): Uint8Array {
  return toBinary(
    CancelResponseSchema,
    create(CancelResponseSchema, { status: { callId: CALL_ID, op: ID, state } }),
  );
}

interface World extends Rig {
  readonly ostrel: Ostrel;
}

async function world(): Promise<World> {
  const rigged = await rig();
  return { ...rigged, ostrel: new Ostrel(rigged.gateway, deps) };
}

async function accepting(peer: Rig['peer']): Promise<PeerStream> {
  const arrived = await bounded('the stream', peer.nextStream());
  arrived.open();
  arrived.write(accepted());
  return arrived;
}

function finalOf(code: OutcomeCode, init: Parameters<typeof ended>[1] = {}): Uint8Array {
  return ended(code, init);
}

async function answered(w: World, frame: Uint8Array, options?: CallOptions): Promise<unknown> {
  const calling = w.ostrel.call(opOf(), request, options);
  const arrived = await accepting(w.peer);
  arrived.write(frame);
  return bounded('the call', calling);
}

describe('a call that ends with a response', () => {
  it('is the response in an ok result, which is what a caller that does not throw gets', async () => {
    const w = await world();
    const outcome = (await answered(w, completed(statusBytes))) as { ok: true; value: CallStatus };
    expect(outcome.ok).toBe(true);
    expect(outcome.value).toEqual(status);
  });

  it.each<readonly [CallOptions]>([[{}], [{ throwOnError: false }]])(
    'is the same where the options are %j',
    async (options) => {
      const w = await world();
      expect(await answered(w, completed(statusBytes), options)).toEqual({
        ok: true,
        value: status,
      });
    },
  );

  it('is the response itself where the caller asked for it to throw', async () => {
    const w = await world();
    expect(await answered(w, completed(statusBytes), { throwOnError: true })).toEqual(status);
  });

  it('is handed the progress its responder reports', async () => {
    const w = await world();
    const reports: unknown[] = [];
    const calling = w.ostrel.call(opOf(), request, {
      onProgress: (report) => reports.push(report),
    });
    const arrived = await accepting(w.peer);
    arrived.write(progress(40, 'halfway'));
    arrived.write(completed(statusBytes));
    await bounded('the call', calling);
    expect(reports).toEqual([{ percent: 40, message: 'halfway', atMs: undefined }]);
  });
});

describe('a call that ends with an error its op declares', () => {
  const declaredFrame = (message = '', retryable = false): Uint8Array =>
    serverFrame({
      frame: {
        case: 'final',
        value: {
          outcome: {
            code: OutcomeCode.APP_ERROR,
            executed: Executed.YES,
            appError: {
              type: 'acme.Gone',
              payload: toBinary(
                GetCallRequestSchema,
                create(GetCallRequestSchema, { callId: 'x' }),
              ),
              message,
              retryable,
            },
          },
        },
      },
    });

  it('is the error the op declares, with what the responder said of it and that it ran', async () => {
    const w = await world();
    expect(await answered(w, declaredFrame('none left', true))).toEqual({
      ok: false,
      failure: {
        kind: 'declared',
        error: GONE,
        message: 'none left',
        retryable: true,
        executed: 'yes',
      },
    });
  });

  it('has no message where the responder gave none', async () => {
    const w = await world();
    const outcome = (await answered(w, declaredFrame())) as { failure: { message: unknown } };
    expect(outcome.failure.message).toBeUndefined();
  });

  it('is thrown, as the failure of the error, where the caller asked for it to throw', async () => {
    const w = await world();
    const thrown = await answered(w, declaredFrame('none left'), { throwOnError: true }).catch(
      (error: unknown) => error,
    );
    expect(thrown).toBeInstanceOf(OstrelCallError);
    expect((thrown as OstrelCallError).failure).toEqual({
      kind: 'declared',
      error: GONE,
      message: 'none left',
      retryable: false,
      executed: 'yes',
    });
    expect((thrown as OstrelCallError).message).toBe(
      'the op reported an error it declares: none left',
    );
  });

  it('is a failure of the responder, which ran, where the error is none the op declares', async () => {
    const w = await world();
    const frame = serverFrame({
      frame: {
        case: 'final',
        value: {
          outcome: {
            code: OutcomeCode.APP_ERROR,
            executed: Executed.YES,
            appError: { type: 'acme.Other', payload: new Uint8Array() },
          },
        },
      },
    });
    expect(await answered(w, frame)).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'RESPONDER_FAILED',
        executed: 'yes',
        detail: 'the responder reported `acme.Other`, which the op does not declare',
        detailCode: 'UNDECLARED_ERROR',
        interruption: { kind: 'undeclared_error', cause: undefined },
      }),
    });
  });

  it('is an unreadable response where the payload of the error is no message', async () => {
    const w = await world();
    const frame = serverFrame({
      frame: {
        case: 'final',
        value: {
          outcome: {
            code: OutcomeCode.APP_ERROR,
            executed: Executed.YES,
            appError: { type: 'acme.Gone', payload: Uint8Array.from([0xff, 0xff, 0xff]) },
          },
        },
      },
    });
    expect(await answered(w, frame)).toEqual({
      ok: false,
      failure: unreadable('yes'),
    });
  });
});

describe('a call that ends without a response', () => {
  it('is the failure the outcome carries, in every field of it', async () => {
    const w = await world();
    const outcome = await answered(
      w,
      finalOf(OutcomeCode.THROTTLED, { executed: WireExecuted.NO, retryAfter: { seconds: 2n } }),
    );
    expect(outcome).toEqual({
      ok: false,
      failure: ostrelFailure({ code: 'THROTTLED', executed: 'no', retryAfterMs: 2_000 }),
    });
  });

  it('is thrown, with the failure on it, where the caller asked for it to throw', async () => {
    const w = await world();
    const thrown = await answered(
      w,
      finalOf(OutcomeCode.THROTTLED, { executed: WireExecuted.NO }),
      { throwOnError: true },
    ).catch((error: unknown) => error);
    expect(thrown).toBeInstanceOf(OstrelCallError);
    expect((thrown as OstrelCallError).message).toBe('the call ended THROTTLED, executed NO');
    expect((thrown as OstrelCallError).failure).toEqual(
      ostrelFailure({ code: 'THROTTLED', executed: 'no' }),
    );
  });

  it('is an unreadable response where the response is no message', async () => {
    const w = await world();
    expect(await answered(w, completed(Uint8Array.from([0xff, 0xff, 0xff])))).toEqual({
      ok: false,
      failure: unreadable('yes'),
    });
  });
});

describe('a call that is refused before anything is sent', () => {
  it.each([
    [
      'a key named for an op that takes none from the header',
      {},
      { idempotencyKey: 'k' },
      `an idempotency key cannot be named: the op \`${ID}\` does not take its key from the call's header`,
    ],
    [
      'a key named for an op keyed by its request',
      { keying: 'request' as const },
      { idempotencyKey: 'k' },
      `an idempotency key cannot be named: the op \`${ID}\` does not take its key from the call's header`,
    ],
    [
      'a key that is empty',
      { keying: 'header' as const },
      { idempotencyKey: '' },
      `the idempotency key of \`${ID}\` is empty`,
    ],
    [
      'a target group for an op with none',
      {},
      { targetGroup: 'billing' },
      `a target group cannot be named: the op \`${ID}\` does not dispatch to a named group`,
    ],
  ])('is refused for %s, as rejected and not run', async (_what, change, options, why) => {
    const w = await world();
    const outcome = await w.ostrel.call(opOf(change), request, options);
    expect(outcome).toEqual({ ok: false, failure: refusedFor(why) });
    expect(w.peer.streamsReceived).toBe(0);
  });

  it('is thrown as the same failure where the caller asked for it to throw', async () => {
    const w = await world();
    const thrown = await w.ostrel
      .call(opOf(), request, { targetGroup: 'x', throwOnError: true })
      .catch((error: unknown) => error);
    expect(thrown).toBeInstanceOf(OstrelCallError);
    expect((thrown as OstrelCallError).failure).toEqual(
      refusedFor(
        `a target group cannot be named: the op \`${ID}\` does not dispatch to a named group`,
      ),
    );
  });
});

describe('a call that is started', () => {
  it('is a handle with the id of the call, which answers how it ends', async () => {
    const w = await world();
    const starting = w.ostrel.start(opOf(), request);
    const arrived = await accepting(w.peer);
    const started = (await bounded('the start', starting)) as {
      ok: true;
      value: CallHandle<CallStatus, Declared, CallOptions>;
    };
    expect(started.value.callId).toBe(CALL_ID);
    const result = started.value.result();
    arrived.write(completed(statusBytes));
    expect(await bounded('the result', result)).toEqual({ ok: true, value: status });
  });

  it('is the handle itself where the caller asked for it to throw, whose result then throws too', async () => {
    const w = await world();
    const starting = w.ostrel.start(opOf(), request, { throwOnError: true });
    const arrived = await accepting(w.peer);
    const handle = await bounded('the start', starting);
    const result = handle.result().catch((error: unknown) => error);
    arrived.write(finalOf(OutcomeCode.THROTTLED));
    expect(await bounded('the result', result)).toBeInstanceOf(OstrelCallError);
  });

  it('is a failure where the call ended before it was accepted, thrown where the caller asked', async () => {
    const w = await world();
    const starting = w.ostrel
      .start(opOf(), request, { throwOnError: true })
      .catch((error: unknown) => error);
    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.open();
    arrived.write(finalOf(OutcomeCode.THROTTLED));
    expect(await bounded('the start', starting)).toBeInstanceOf(OstrelCallError);
  });

  it('is a handle that cancels the call and detaches from it', async () => {
    const w = await world();
    const starting = w.ostrel.start(opOf(), request);
    const first = await accepting(w.peer);
    const started = (await bounded('the start', starting)) as {
      value: CallHandle<CallStatus, Declared, CallOptions>;
    };
    const detached = started.value.detach();
    await bounded('the header', first.nextRequest());
    expect(
      decodeOf(InvokeClientFrameSchema, await bounded('the detach', first.nextRequest())).frame
        .case,
    ).toBe('detach');
    first.finish(0);
    await bounded('the detach', detached);
    const cancelling = started.value.cancel('why');
    const arrived = await bounded('the cancel', w.peer.nextStream());
    arrived.open();
    arrived.write(cancelAnswer(CallState.RUNNING));
    arrived.finish(0);
    expect(await bounded('the snapshot', cancelling)).toEqual({
      callId: CALL_ID,
      op: ID,
      state: 'RUNNING',
      cancelRequested: false,
      deadlineMs: undefined,
      completion: undefined,
    });
  });
});

describe('a call that is attached to', () => {
  it('is a running handle, asked for the op the stub names', async () => {
    const w = await world();
    const attaching = w.ostrel.attach(opOf(), CALL_ID);
    const arrived = await bounded('the stream', w.peer.nextStream());
    const frame = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect(frame.frame).toEqual({
      case: 'header',
      value: create(AttachHeaderSchema, { callId: CALL_ID, expectedOp: ID }),
    });
    arrived.open();
    arrived.write(accepted());
    const attached = (await bounded('the attach', attaching)) as {
      ok: true;
      value: { running: true; handle: { callId: string } };
    };
    expect(attached.value).toMatchObject({ running: true, handle: { callId: CALL_ID } });
  });

  it('is how the call ended where it had ended, as an outcome', async () => {
    const w = await world();
    const attaching = w.ostrel.attach(opOf(), CALL_ID);
    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.open();
    arrived.write(completed(statusBytes));
    expect(await bounded('the attach', attaching)).toEqual({
      ok: true,
      value: { running: false, outcome: { ok: true, value: status } },
    });
  });

  it('is the response itself, as the outcome, where it was asked to throw and the call had ended well', async () => {
    const w = await world();
    const attaching = w.ostrel.attach(opOf(), CALL_ID, { throwOnError: true, timeoutMs: 5_000 });
    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.open();
    arrived.write(completed(statusBytes));
    expect(await bounded('the attach', attaching)).toEqual({ running: false, outcome: status });
  });

  it.each([
    ['an id that is no call id', 'nope', {}, '`nope` is no call id'],
    [
      'a timeout that is nothing',
      CALL_ID,
      { timeoutMs: 0 },
      'the timeout of the call is not valid: a call timeout must be longer than no time at all',
    ],
  ])('is refused for %s, as rejected and not run', async (_what, callId, options, why) => {
    const w = await world();
    expect(await w.ostrel.attach(opOf(), callId, options)).toEqual({
      ok: false,
      failure: refusedFor(why),
    });
    expect(w.peer.streamsReceived).toBe(0);
  });
});

describe('what is asked of Ostrel besides a call', () => {
  it('is an attach the gateway refuses, which is a failure of the attach', async () => {
    const w = await world();
    const attaching = w.ostrel.attach(opOf(), CALL_ID);
    (await bounded('the stream', w.peer.nextStream())).trailersOnly(5, 'no such call');
    expect(await bounded('the attach', attaching)).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'UNAVAILABLE',
        executed: 'unknown',
        detail:
          "the call's stream broke before Ostrel accepted the call, which may have admitted it already: the gateway ended the call's stream NOT_FOUND: no such call",
        interruption: { kind: 'before_accepted', cause: { kind: 'rpc', code: 'NOT_FOUND' } },
      }),
    });
  });

  it('is a cancel by id and a status read, each answering where the call stands', async () => {
    const w = await world();
    const cancelling = w.ostrel.cancel(CALL_ID, 'why');
    const first = await bounded('the cancel', w.peer.nextStream());
    first.open();
    first.write(cancelAnswer(CallState.RUNNING));
    first.finish(0);
    expect(await bounded('the snapshot', cancelling)).toEqual({
      callId: CALL_ID,
      op: ID,
      state: 'RUNNING',
      cancelRequested: false,
      deadlineMs: undefined,
      completion: undefined,
    });
    const reading = w.ostrel.callStatus(CALL_ID);
    const second = await bounded('the read', w.peer.nextStream());
    second.open();
    second.write(
      toBinary(
        CallStatusSchema,
        create(CallStatusSchema, { callId: CALL_ID, op: ID, state: CallState.COMPLETED }),
      ),
    );
    second.finish(0);
    expect(await bounded('the snapshot', reading)).toEqual({
      callId: CALL_ID,
      op: ID,
      state: 'COMPLETED',
      cancelRequested: false,
      deadlineMs: undefined,
      completion: undefined,
    });
  });
});

const TRACED: RemoteTrace = {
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
};

const TRACED_ON_THE_WIRE = {
  traceparent: '00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01',
  tracestate: 'vendor=a',
  baggage: 'tier=gold,user=ana%20maria',
};

/** The trace the header of the first message of a call stream carries, none where it carries none. */
async function traceOfInvoke(arrived: PeerStream): Promise<TraceContext | undefined> {
  const frame = decodeOf(
    InvokeClientFrameSchema,
    await bounded('the header', arrived.nextRequest()),
  );
  if (frame.frame.case !== 'header') {
    throw new Error('the first message of a call was to be its header');
  }
  return frame.frame.value.trace;
}

describe('a call made inside a trace', () => {
  it('carries the trace and the baggage of the caller in its header, the baggage in the order of its keys', async () => {
    const w = await world();
    const calling = inContext(contextOf(TRACED), () => w.ostrel.call(opOf(), request));
    const arrived = await accepting(w.peer);
    expect(await traceOfInvoke(arrived)).toEqual(create(TraceContextSchema, TRACED_ON_THE_WIRE));
    arrived.write(completed(statusBytes));
    await bounded('the call', calling);
  });

  it('carries the baggage alone where the caller is in no span', async () => {
    const w = await world();
    const calling = inContext(contextOf({ baggage: [['tier', 'gold']] }), () =>
      w.ostrel.call(opOf(), request),
    );
    const arrived = await accepting(w.peer);
    expect(await traceOfInvoke(arrived)).toEqual(
      create(TraceContextSchema, { traceparent: '', tracestate: '', baggage: 'tier=gold' }),
    );
    arrived.write(completed(statusBytes));
    await bounded('the call', calling);
  });

  it('carries none where the caller is in none', async () => {
    const w = await world();
    const calling = w.ostrel.call(opOf(), request);
    const arrived = await accepting(w.peer);
    expect(await traceOfInvoke(arrived)).toBeUndefined();
    arrived.write(completed(statusBytes));
    await bounded('the call', calling);
  });

  it('is attached to again, after its stream broke, in the trace it was started in and not in the one the caller is in by then', async () => {
    const w = await world();
    const starting = inContext(contextOf(TRACED), () => w.ostrel.start(opOf(), request));
    const first = await accepting(w.peer);
    expect(await traceOfInvoke(first)).toEqual(create(TraceContextSchema, TRACED_ON_THE_WIRE));
    const started = (await bounded('the start', starting)) as {
      ok: true;
      value: CallHandle<CallStatus, Declared, CallOptions>;
    };
    const result = inContext(contextOf({ baggage: [['elsewhere', 'yes']] }), () =>
      started.value.result(),
    );
    first.finish(14, 'draining');
    await bounded('the wait to be asleep', w.manual.untilAsleep(waits.reattachBackoff, 1));
    w.manual.advance(100);
    const second = await bounded('the re-attach', w.peer.nextStream());
    const attach = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', second.nextRequest()),
    );
    if (attach.frame.case !== 'header') {
      throw new Error('the first message of an attach was to be its header');
    }
    expect(attach.frame.value.trace).toEqual(create(TraceContextSchema, TRACED_ON_THE_WIRE));
    second.open();
    second.write(accepted({ attached: true }));
    second.write(completed(statusBytes));
    await bounded('the result', result);
  });
});

describe('an attach made inside a trace', () => {
  it('carries the trace of the caller in its header', async () => {
    const w = await world();
    const attaching = inContext(contextOf(TRACED), () => w.ostrel.attach(opOf(), CALL_ID));
    const arrived = await bounded('the stream', w.peer.nextStream());
    const frame = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect(frame.frame).toEqual({
      case: 'header',
      value: create(AttachHeaderSchema, {
        callId: CALL_ID,
        expectedOp: ID,
        trace: create(TraceContextSchema, TRACED_ON_THE_WIRE),
      }),
    });
    arrived.open();
    arrived.write(accepted({ attached: true }));
    await bounded('the attach', attaching);
  });

  it('carries none where the caller is in none', async () => {
    const w = await world();
    const attaching = w.ostrel.attach(opOf(), CALL_ID);
    const arrived = await bounded('the stream', w.peer.nextStream());
    const frame = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    if (frame.frame.case !== 'header') {
      throw new Error('the first message of an attach was to be its header');
    }
    expect(frame.frame.value.trace).toBeUndefined();
    arrived.open();
    arrived.write(accepted({ attached: true }));
    await bounded('the attach', attaching);
  });
});
