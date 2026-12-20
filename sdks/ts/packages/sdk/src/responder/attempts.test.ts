import { SpanStatusCode } from '@opentelemetry/api';
import { describe, expect, it } from 'vitest';

import { deferred } from '../deferred.js';
import { bounded } from '../testing/bounded.js';
import { installContextManager } from '../testing/otel-context.js';
import { recordSpans } from '../testing/recording-tracer.js';
import { details } from '../testing/ctx.js';
import { ManualTime } from '../testing/manual-time.js';
import { until } from '../testing/until.js';
import { recordingLog } from '../testing/recording-log.js';
import { declared, type DeclaredErrors, type OpSpec } from '../ops.js';
import { waits } from '../time.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
  type CallStatus,
  type GetCallRequest,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { unaryServing } from './answer.js';
import { Attempts, AttemptsError } from './attempts.js';
import type { Cancelled, Ctx } from './ctx.js';
import type { Invoked } from './frames.js';
import type { Handler } from './handlers.js';
import type { Handled, Start } from './serving.js';
import type { StreamStart } from './stream-start.js';
import { traceReport } from './trace.js';

installContextManager();
const spans = recordSpans();

const REG = 'r_01890a5d-ac96-774b-bcce-b302099a8058';
const CALL = 'c_01890a5d-ac96-774b-bcce-b302099a8057';
const REF = { callId: CALL, branch: '', attempt: 2 };
const OTHER = { callId: CALL, branch: '', attempt: 3 };
const PARENT = '00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01';

const bytes = (...values: number[]): Uint8Array => Uint8Array.from(values);

function invoked(
  changes: {
    attempt?: typeof REF;
    payload?: Uint8Array;
    timeLeftMs?: number;
    stream?: StreamStart;
    trace?: { traceparent: string; tracestate: string; baggage: string };
  } = {},
): Invoked {
  return {
    regId: REG,
    op: 'acme.v1.Orders/Create',
    payload: changes.payload ?? bytes(9),
    timeLeftMs: changes.timeLeftMs,
    stream: changes.stream,
    details: details({ attempt: changes.attempt ?? REF, trace: changes.trace }),
  };
}

function handler(
  run: (ctx: Ctx, start: Start) => Promise<Handled>,
  shape: Handler['shape'] = 'unary',
): Handler {
  return { op: 'acme.v1.Orders/Create', contract: 'c', shape, run };
}

function made() {
  const manual = new ManualTime();
  const log = recordingLog();
  const attempts = new Attempts(manual.time(), log);
  return { manual, log, attempts };
}

/** The reason the handler of a gated attempt is stopped for, once it is. */
function stopped(rig: ReturnType<typeof gated>): Promise<Cancelled> {
  const ctx = rig.seen.ctx;
  if (ctx === undefined) {
    throw new Error('the handler never started');
  }
  return ctx.cancelled();
}

const response = (...values: number[]): Handled => ({
  kind: 'response',
  payload: bytes(...values),
});

/** A handler that waits for the test to let it return. */
function gated(result: Handled) {
  const release = deferred();
  const seen: { ctx: Ctx | undefined } = { ctx: undefined };
  return {
    release: release.resolve,
    seen,
    handler: handler(async (ctx) => {
      seen.ctx = ctx;
      await release.promise;
      return result;
    }),
  };
}

describe('the attempts a responder holds', () => {
  it('start the handler with the request, and owe the node its response once it returned', async () => {
    const { attempts } = made();
    const starts: Start[] = [];
    attempts.start(
      invoked(),
      handler((_ctx, start) => {
        starts.push(start);
        return Promise.resolve(response(1, 2));
      }),
    );
    await bounded('the handler', attempts.finishedWake.wait());
    expect(starts).toEqual([{ kind: 'unary', payload: bytes(9) }]);
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'response', payload: bytes(1, 2) } },
    ]);
    expect(attempts.dueResults()).toEqual([]);
    expect(attempts.isEmpty()).toBe(false);
  });

  it('owe nothing while the handler runs, and are listed in flight in a stable order', () => {
    const { attempts } = made();
    const later = gated(response());
    const earlier = gated(response());
    attempts.start(invoked({ attempt: OTHER }), later.handler);
    attempts.start(invoked(), earlier.handler);
    expect(attempts.dueResults()).toEqual([]);
    expect(attempts.inFlight()).toEqual([REF, OTHER]);
  });

  it('refuse an attempt that is already held, running or not yet acknowledged', () => {
    const { attempts } = made();
    attempts.start(invoked(), gated(response()).handler);
    expect(() => {
      attempts.start(invoked(), gated(response()).handler);
    }).toThrow(new AttemptsError(`the attempt ${CALL}//2 is already running`));
    expect(() => {
      attempts.reportUnrunnable(REF, 'no_handler');
    }).toThrow(new AttemptsError(`the attempt ${CALL}//2 is already running`));
  });

  it('end the attempt when the node accepts the result, or refuses it for good', async () => {
    const { attempts } = made();
    attempts.start(
      invoked(),
      handler(() => Promise.resolve(response())),
    );
    await attempts.finishedWake.wait();
    attempts.dueResults();
    expect(attempts.acknowledged(REF, { accepted: true, retry: false })).toBe('accepted');
    expect(attempts.isEmpty()).toBe(true);
    attempts.reportUnrunnable(OTHER, 'no_handler');
    attempts.dueResults();
    expect(attempts.acknowledged(OTHER, { accepted: false, retry: false })).toBe('refused');
    expect(attempts.isEmpty()).toBe(true);
  });

  it('know nothing of an acknowledgement for an attempt they do not owe a result for', () => {
    const { attempts } = made();
    expect(attempts.acknowledged(REF, { accepted: true, retry: false })).toBe('unknown');
    attempts.start(invoked(), gated(response()).handler);
    expect(attempts.acknowledged(REF, { accepted: true, retry: false })).toBe('unknown');
    expect(attempts.inFlight()).toEqual([REF]);
  });

  it('record an attempt no handler can run as the failure it is, owed like any result', () => {
    const { attempts } = made();
    attempts.reportUnrunnable(REF, 'unknown_registration');
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'unknown_registration' } },
    ]);
  });

  it('fail an attempt whose handler serves another exchange pattern than the invocation', () => {
    const { attempts } = made();
    attempts.start(
      invoked(),
      handler(() => Promise.resolve(response()), 'channel'),
    );
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'wrong_pattern' } },
    ]);
  });

  it('report a handler that failed with an error the op does not declare, and log why, not the node', async () => {
    const { attempts, log } = made();
    attempts.start(
      invoked(),
      handler(() => Promise.resolve({ kind: 'undeclared', description: 'db password is hunter2' })),
    );
    await attempts.finishedWake.wait();
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'undeclared' } },
    ]);
    expect(log.entries).toEqual([
      {
        level: 'error',
        message: 'a handler failed with an error the op does not declare: db password is hunter2',
      },
    ]);
  });

  it('report a handler that panicked, and log it', async () => {
    const { attempts, log } = made();
    attempts.start(
      invoked(),
      handler(() => Promise.reject(new Error('boom'))),
    );
    await attempts.finishedWake.wait();
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'panicked' } },
    ]);
    expect(log.entries).toEqual([{ level: 'error', message: 'a handler panicked: Error: boom' }]);
  });

  it('report a handler that threw before it returned a promise as a panic, not as a crash of the responder', async () => {
    const { attempts } = made();
    attempts.start(
      invoked(),
      handler(() => {
        throw new Error('sync');
      }),
    );
    await attempts.finishedWake.wait();
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'panicked' } },
    ]);
  });

  it('run the handler in the trace the node named, with its baggage, before its first await', async () => {
    const { attempts } = made();
    const seen: unknown[] = [];
    const trace = { traceparent: PARENT, tracestate: 'a=b', baggage: 'k=v%2Fw' };
    const before = spans.length;
    attempts.start(
      invoked({ trace }),
      handler(() => {
        seen.push(traceReport());
        return Promise.resolve(response());
      }),
    );
    await attempts.finishedWake.wait();
    expect(seen).toEqual([{ trace_id: '0af7651916cd43dd8448eb211c80319c', baggage: { k: 'v/w' } }]);
    expect(spans[before]?.name).toBe('ostrel.handle acme.v1.Orders/Create');
    expect(spans[before]?.options?.attributes).toEqual({
      'rpc.system': 'ostrel',
      'ostrel.op': 'acme.v1.Orders/Create',
      'ostrel.call_id': CALL,
    });
    expect(spans[before]?.status).toBeUndefined();
    expect(spans[before]?.ended).toBe(1);
  });

  it.each<[string, () => Promise<Handled>, string]>([
    [
      'a declared error',
      () =>
        Promise.resolve({
          kind: 'declared',
          typeName: 't',
          payload: bytes(1),
          retryable: false,
          message: 'm',
        }),
      'the handler answered with a declared error',
    ],
    [
      'an error the op does not declare',
      () => Promise.resolve({ kind: 'undeclared', description: 'x' }),
      'the handler failed with an error the op does not declare',
    ],
    [
      'a cancel',
      () => Promise.resolve({ kind: 'cancelled' }),
      'the handler stopped because its call was cancelled',
    ],
    ['a throw', () => Promise.reject(new Error('boom')), 'the handler did not finish'],
  ])(
    'mark the span of a handler that ended with %s as an error that says so, and end it',
    async (_name, run, why) => {
      const { attempts } = made();
      const before = spans.length;
      attempts.start(invoked(), handler(run));
      await attempts.finishedWake.wait();
      expect(spans[before]?.status).toEqual({ code: SpanStatusCode.ERROR, message: why });
      expect(spans[before]?.ended).toBe(1);
    },
  );
});

describe('the result an attempt owes, sent again', () => {
  async function owing() {
    const rig = made();
    rig.attempts.start(
      invoked(),
      handler(() => Promise.resolve(response(5))),
    );
    await rig.attempts.finishedWake.wait();
    rig.attempts.dueResults();
    return rig;
  }

  it('is sent again after 100 ms, then 200, doubling, when the node asks for it again', async () => {
    const { attempts, manual } = await owing();
    expect(attempts.acknowledged(REF, { accepted: false, retry: true })).toBe('send_again');
    expect(attempts.nextRetryDue()).toBe(100);
    attempts.retryDue(99);
    expect(attempts.dueResults()).toEqual([]);
    manual.advance(100);
    attempts.retryDue(100);
    expect(attempts.dueResults()).toHaveLength(1);
    expect(attempts.acknowledged(REF, { accepted: false, retry: true })).toBe('send_again');
    expect(attempts.nextRetryDue()).toBe(300);
    attempts.retryDue(300);
    expect(attempts.dueResults()).toHaveLength(1);
  });

  it('is sent again with the bytes it was first sent with, the handler not run again', async () => {
    const { attempts } = await owing();
    attempts.acknowledged(REF, { accepted: false, retry: true });
    attempts.retryDue(100);
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'response', payload: bytes(5) } },
    ]);
  });

  it('is never waited for longer than the heartbeat interval', async () => {
    const { attempts } = await owing();
    attempts.resendWithin(150);
    attempts.acknowledged(REF, { accepted: false, retry: true });
    attempts.retryDue(100);
    attempts.dueResults();
    attempts.acknowledged(REF, { accepted: false, retry: true });
    expect(attempts.nextRetryDue()).toBe(150);
  });

  it('has no due moment while no result waits to be sent again', async () => {
    const { attempts } = await owing();
    expect(attempts.nextRetryDue()).toBeUndefined();
  });

  it('is sent again at once, the backoff begun anew, to a node that never saw it', async () => {
    const { attempts } = await owing();
    attempts.acknowledged(REF, { accepted: false, retry: true });
    attempts.retryDue(100);
    attempts.dueResults();
    attempts.acknowledged(REF, { accepted: false, retry: true });
    attempts.resendAll();
    expect(attempts.dueResults()).toHaveLength(1);
    attempts.acknowledged(REF, { accepted: false, retry: true });
    expect(attempts.nextRetryDue()).toBe(100);
  });

  it('leaves a running attempt alone when every result is sent again', () => {
    const { attempts } = made();
    attempts.start(invoked(), gated(response()).handler);
    attempts.resendAll();
    expect(attempts.dueResults()).toEqual([]);
  });
});

describe('the deadline of an attempt', () => {
  it('stops the handler when the time its node said it has left passes, and not by force', async () => {
    const { attempts, manual } = made();
    const rig = gated({ kind: 'cancelled' });
    attempts.start(invoked({ timeLeftMs: 500 }), rig.handler);
    await manual.untilDue(waits.handlerDeadline, [500]);
    expect(rig.seen.ctx?.cancellation).toBeUndefined();
    manual.advance(500);
    expect(await bounded('the deadline stop', stopped(rig))).toEqual({ kind: 'deadline_passed' });
    expect(attempts.dueResults()).toEqual([]);
    expect(attempts.inFlight()).toEqual([REF]);
  });

  it('holds a cancellation the handler returned for a deadline only this runtime noticed', async () => {
    const { attempts, manual } = made();
    const rig = gated({ kind: 'cancelled' });
    attempts.start(invoked({ timeLeftMs: 500 }), rig.handler);
    await manual.untilDue(waits.handlerDeadline, [500]);
    manual.advance(500);
    await bounded('the deadline stop', stopped(rig));
    rig.release();
    await bounded('the handler to return', attempts.finishedWake.wait());
    expect(attempts.dueResults()).toEqual([]);
    expect(attempts.inFlight()).toEqual([REF]);
    attempts.stop(REF, { kind: 'requested', reason: 'caller' });
    expect(attempts.dueResults()).toEqual([{ attempt: REF, reported: { kind: 'cancelled' } }]);
  });

  it('holds the cancellation until the node says the attempt is gone, and then owes nothing', async () => {
    const { attempts, manual } = made();
    const rig = gated({ kind: 'cancelled' });
    attempts.start(invoked({ timeLeftMs: 500 }), rig.handler);
    await manual.untilDue(waits.handlerDeadline, [500]);
    manual.advance(500);
    await bounded('the deadline stop', stopped(rig));
    rig.release();
    await bounded('the handler to return', attempts.finishedWake.wait());
    attempts.gone(REF);
    expect(attempts.isEmpty()).toBe(true);
    expect(attempts.dueResults()).toEqual([]);
  });

  it('reports a cancellation the node asked for at once, deadline or not', async () => {
    const { attempts } = made();
    const rig = gated({ kind: 'cancelled' });
    attempts.start(invoked(), rig.handler);
    attempts.stop(REF, { kind: 'requested', reason: 'caller' });
    rig.release();
    await attempts.finishedWake.wait();
    expect(attempts.dueResults()).toEqual([{ attempt: REF, reported: { kind: 'cancelled' } }]);
  });

  it('reports a cancellation after the node asked for it even where the deadline came first', async () => {
    const { attempts, manual } = made();
    const rig = gated({ kind: 'cancelled' });
    attempts.start(invoked({ timeLeftMs: 500 }), rig.handler);
    await manual.untilDue(waits.handlerDeadline, [500]);
    manual.advance(500);
    await bounded('the deadline stop', stopped(rig));
    attempts.stop(REF, { kind: 'requested', reason: 'caller' });
    rig.release();
    await attempts.finishedWake.wait();
    expect(rig.seen.ctx?.cancellation).toEqual({ kind: 'deadline_passed' });
    expect(attempts.dueResults()).toEqual([{ attempt: REF, reported: { kind: 'cancelled' } }]);
  });

  it('stops a handler at once for a deadline that has passed already', () => {
    const { attempts } = made();
    const rig = gated(response());
    attempts.start(invoked({ timeLeftMs: 0 }), rig.handler);
    expect(rig.seen.ctx?.cancellation).toEqual({ kind: 'deadline_passed' });
  });

  it('leaves no timer behind once the handler returned before its deadline', async () => {
    const { attempts, manual } = made();
    const rig = gated(response());
    attempts.start(invoked({ timeLeftMs: 500 }), rig.handler);
    await manual.untilAsleep(waits.handlerDeadline, 1);
    rig.release();
    await attempts.finishedWake.wait();
    await manual.untilAsleep(waits.handlerDeadline, 0);
    expect(attempts.dueResults()).toHaveLength(1);
  });

  it('has no deadline timer where the node said nothing of the time left', () => {
    const { attempts, manual } = made();
    attempts.start(invoked(), gated(response()).handler);
    expect(manual.started(waits.handlerDeadline)).toBe(0);
  });

  it('is no stop of an attempt the responder no longer holds', () => {
    const { attempts } = made();
    attempts.stop(REF, { kind: 'requested', reason: 'x' });
    attempts.gone(REF);
    expect(attempts.isEmpty()).toBe(true);
  });

  it('keeps the first reason an attempt was stopped for', () => {
    const { attempts } = made();
    const rig = gated(response());
    attempts.start(invoked(), rig.handler);
    attempts.stop(REF, { kind: 'drain_timeout' });
    attempts.stop(REF, { kind: 'requested', reason: 'late' });
    expect(rig.seen.ctx?.cancellation).toEqual({ kind: 'drain_timeout' });
  });

  it('tells a handler the node holds its attempt no more, and forgets the attempt', () => {
    const { attempts } = made();
    const rig = gated(response());
    attempts.start(invoked(), rig.handler);
    attempts.gone(REF);
    expect(rig.seen.ctx?.cancellation).toEqual({ kind: 'gone' });
    expect(attempts.inFlight()).toEqual([]);
  });

  it('reports a handler that finished after its attempt was forgotten as nothing', async () => {
    const { attempts } = made();
    const rig = gated(response());
    attempts.start(invoked(), rig.handler);
    attempts.gone(REF);
    rig.release();
    await bounded('the handler to return', attempts.finishedWake.wait());
    expect(attempts.dueResults()).toEqual([]);
  });
});

describe('the drain timeout', () => {
  it('stops the handlers it selects for good and reports them failed, leaving the others running', () => {
    const { attempts } = made();
    const one = gated(response());
    const two = gated(response());
    attempts.start(invoked(), one.handler);
    attempts.start(invoked({ attempt: OTHER }), two.handler);
    attempts.stopForDrain((attempt) => attempt.attempt === 2);
    expect(one.seen.ctx?.cancellation).toEqual({ kind: 'drain_timeout' });
    expect(two.seen.ctx?.cancellation).toBeUndefined();
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'drain_timeout' } },
    ]);
  });

  it('reports a held cancellation as failed too, and keeps what was reported already', async () => {
    const { attempts, manual } = made();
    const held = gated({ kind: 'cancelled' });
    attempts.start(invoked({ timeLeftMs: 5 }), held.handler);
    await manual.untilDue(waits.handlerDeadline, [5]);
    manual.advance(5);
    await bounded('the deadline stop', stopped(held));
    held.release();
    await bounded('the handler to return', attempts.finishedWake.wait());
    attempts.reportUnrunnable(OTHER, 'no_handler');
    attempts.stopForDrain(() => true);
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'drain_timeout' } },
      { attempt: OTHER, reported: { kind: 'failed', failed: 'no_handler' } },
    ]);
  });

  it('is not what a handler that finishes afterwards changes', async () => {
    const { attempts } = made();
    const rig = gated(response(1));
    attempts.start(invoked(), rig.handler);
    attempts.stopForDrain(() => true);
    rig.release();
    await bounded('the handler to return', attempts.finishedWake.wait());
    expect(attempts.dueResults()).toEqual([
      { attempt: REF, reported: { kind: 'failed', failed: 'drain_timeout' } },
    ]);
  });
});

describe('the progress an attempt reports', () => {
  it('is sent at once, and then at most once a second, the latest report replacing those between', () => {
    const { attempts } = made();
    const rig = gated(response());
    attempts.start(invoked(), rig.handler);
    rig.seen.ctx?.progress(10, 'a');
    expect(attempts.nextProgressDue(0)).toBe(0);
    expect(attempts.dueProgress(0)).toEqual([
      { attempt: REF, progress: { percent: 10, message: 'a' } },
    ]);
    rig.seen.ctx?.progress(20, 'b');
    rig.seen.ctx?.progress(30, 'c');
    expect(attempts.nextProgressDue(10)).toBe(1_000);
    expect(attempts.dueProgress(999)).toEqual([]);
    expect(attempts.dueProgress(1_000)).toEqual([
      { attempt: REF, progress: { percent: 30, message: 'c' } },
    ]);
    expect(attempts.nextProgressDue(1_000)).toBeUndefined();
  });

  it('wakes the session when a handler reports', () => {
    const { attempts } = made();
    const rig = gated(response());
    attempts.start(invoked(), rig.handler);
    rig.seen.ctx?.progress(1, 'x');
    return bounded('the wake', attempts.progressWake.wait());
  });

  it('is not sent for an attempt that has returned', async () => {
    const { attempts } = made();
    const rig = gated(response());
    attempts.start(invoked(), rig.handler);
    rig.seen.ctx?.progress(1, 'x');
    rig.release();
    await attempts.finishedWake.wait();
    expect(attempts.dueProgress(0)).toEqual([]);
    expect(attempts.nextProgressDue(0)).toBeUndefined();
  });
});

describe('the streams of attempts', () => {
  const channel: StreamStart = {
    kind: 'channel',
    firstItemCarried: false,
    credits: 5,
    creditBytes: 100,
    maxItemBytes: Number.POSITIVE_INFINITY,
    maxItems: undefined,
  };

  const chatting = (run: (start: Extract<Start, { kind: 'stream' }>) => Promise<Handled>) =>
    handler((_ctx, start) => {
      if (start.kind !== 'stream') {
        throw new Error('not a stream');
      }
      return run(start);
    }, 'channel');

  it('hand the handler the channels, the first item the invocation carried first', async () => {
    const { attempts } = made();
    const read: Uint8Array[] = [];
    attempts.start(
      invoked({ stream: { ...channel, firstItemCarried: true } }),
      chatting(async (start) => {
        for await (const item of start.incoming.items()) {
          read.push(item);
        }
        return response();
      }),
    );
    attempts.streamItem(REF, 2, bytes(2));
    attempts.streamHalfClose(REF, 3);
    await attempts.finishedWake.wait();
    expect(read).toEqual([bytes(9), bytes(2)]);
  });

  it('write what the handler sends, in the order of the attempts, and the credit for what it read', async () => {
    const { attempts } = made();
    const release = deferred();
    attempts.start(
      invoked({ attempt: OTHER, stream: channel }),
      chatting(async (start) => {
        await start.sender.send(bytes(7));
        await release.promise;
        return response();
      }),
    );
    attempts.start(
      invoked({ stream: channel }),
      chatting(async (start) => {
        await start.sender.send(bytes(8));
        await release.promise;
        return response();
      }),
    );
    await attempts.progressWake.wait();
    expect(attempts.hasStreamBacklog()).toBe(true);
    expect(attempts.takeStreamFrames(1)).toEqual([
      { attempt: REF, frame: { kind: 'item', seq: 1, payload: bytes(8) } },
    ]);
    expect(attempts.takeStreamFrames(5)).toEqual([
      { attempt: OTHER, frame: { kind: 'item', seq: 1, payload: bytes(7) } },
    ]);
    expect(attempts.hasStreamBacklog()).toBe(false);
    release.resolve();
  });

  it('are not reported done while frames of the stream wait to be written', async () => {
    const { attempts } = made();
    attempts.start(
      invoked({ stream: channel }),
      chatting(async (start) => {
        await start.sender.send(bytes(1));
        return response();
      }),
    );
    await attempts.finishedWake.wait();
    expect(attempts.dueResults()).toEqual([]);
    attempts.takeStreamFrames(5);
    expect(attempts.dueResults()).toHaveLength(1);
  });

  it('pass the credit the caller grants to the handler that waits for it', async () => {
    const { attempts } = made();
    attempts.start(
      invoked({ stream: { ...channel, credits: 0, creditBytes: 0 } }),
      chatting(async (start) => {
        await start.sender.send(bytes(1));
        return response();
      }),
    );
    attempts.streamCredits(REF, 1, 1);
    await attempts.finishedWake.wait();
    expect(attempts.takeStreamFrames(5)).toEqual([
      { attempt: REF, frame: { kind: 'item', seq: 1, payload: bytes(1) } },
    ]);
  });

  it('ignore, with a log, the frames of a stream for an attempt that has none', () => {
    const { attempts, log } = made();
    attempts.start(invoked(), gated(response()).handler);
    attempts.streamItem(REF, 1, bytes(1));
    attempts.streamCredits(OTHER, 1, 1);
    attempts.streamHalfClose(OTHER, 1);
    expect(log.entries.map((entry) => entry.level)).toEqual(['debug', 'debug', 'debug']);
  });

  it('are aborted with the session that carried them, the unary attempts left alone', () => {
    const { attempts } = made();
    const chat = gated(response());
    const unary = gated(response());
    attempts.start(invoked({ stream: channel }), {
      ...chat.handler,
      shape: 'channel',
    });
    attempts.start(invoked({ attempt: OTHER }), unary.handler);
    attempts.abortStreams();
    expect(chat.seen.ctx?.cancellation).toEqual({ kind: 'session_lost' });
    expect(unary.seen.ctx?.cancellation).toBeUndefined();
    expect(attempts.inFlight()).toEqual([OTHER]);
  });
});

describe('the results due, in the order of their attempts', () => {
  it('are by call id, whichever finished first', async () => {
    const { attempts } = made();
    const callOf = (suffix: string): string => `c_01890a5d-ac96-774b-bcce-b302099a80${suffix}`;
    const finished = { count: 0 };
    for (const suffix of ['59', '57', '58']) {
      attempts.start(
        invoked({ attempt: { callId: callOf(suffix), branch: '', attempt: 1 } }),
        handler(() => {
          finished.count += 1;
          return Promise.resolve(response());
        }),
      );
    }
    await until('the three handlers', () => finished.count === 3);
    await new Promise<void>((resolve) => {
      setImmediate(resolve);
    });
    expect(attempts.dueResults().map(({ attempt }) => attempt.callId)).toEqual([
      callOf('57'),
      callOf('58'),
      callOf('59'),
    ]);
  });
});

describe('the progress of several attempts', () => {
  it('is sent in the order of the attempts, whichever reported first', () => {
    const { attempts } = made();
    const later = gated(response());
    const earlier = gated(response());
    attempts.start(invoked({ attempt: OTHER }), later.handler);
    attempts.start(invoked({ attempt: REF }), earlier.handler);
    later.seen.ctx?.progress(1, 'x');
    earlier.seen.ctx?.progress(2, 'y');
    expect(attempts.dueProgress(0).map(({ attempt }) => attempt.attempt)).toEqual([2, 3]);
  });
});

describe('the start of a request-stream', () => {
  it('hands the handler the request the invocation carried', async () => {
    const { attempts } = made();
    const requests: (Uint8Array | undefined)[] = [];
    attempts.start(
      invoked({
        stream: {
          kind: 'requestStream',
          firstItemCarried: false,
          credits: 5,
          creditBytes: 100,
          maxItemBytes: Number.POSITIVE_INFINITY,
          maxItems: undefined,
        },
      }),
      handler((_ctx, start) => {
        requests.push(start.kind === 'stream' ? start.request : undefined);
        return Promise.resolve(response());
      }, 'requestStream'),
    );
    await bounded('the handler', attempts.finishedWake.wait());
    expect(requests).toEqual([bytes(9)]);
  });
});

describe('the attempts in the order of Rust, which is that of the bytes of the UTF-8 of their names', () => {
  const FIRST = { callId: CALL, branch: '\u{ff04}', attempt: 1 };
  const SECOND = { callId: CALL, branch: '\u{1f600}', attempt: 1 };

  async function holding() {
    const rig = made();
    const finished = { count: 0 };
    for (const attempt of [SECOND, FIRST]) {
      rig.attempts.start(
        invoked({ attempt }),
        handler(() => {
          finished.count += 1;
          return Promise.resolve(response());
        }),
      );
    }
    await until('the two handlers', () => finished.count === 2);
    await new Promise<void>((resolve) => {
      setImmediate(resolve);
    });
    return rig;
  }

  it('lists the attempts in flight with U+FF04 (EF BC 84) before U+1F600 (F0 9F 98 80)', async () => {
    const { attempts } = await holding();
    expect(attempts.inFlight()).toEqual([FIRST, SECOND]);
  });

  it('owes the results of attempts of those branches in that order', async () => {
    const { attempts } = await holding();
    expect(attempts.dueResults().map(({ attempt }) => attempt)).toEqual([FIRST, SECOND]);
  });
});

describe('the result of a declared error, sent again', () => {
  const encoded = { count: 0 };
  const errors: DeclaredErrors<string> = {
    decode: () => undefined,
    encode: (error) => {
      encoded.count += 1;
      return { typeName: 'acme.v1.Failure', payload: bytes(encoded.count, error.length) };
    },
  };
  const spec: OpSpec<GetCallRequest, CallStatus, string> = {
    id: 'acme.v1.Orders/Create',
    contentHash: `sha256:${'a'.repeat(64)}`,
    requestType: 'ostrel.gateway.v1.GetCallRequest',
    request: GetCallRequestSchema,
    response: CallStatusSchema,
    errors,
  };

  it('is sent again with the bytes it was first sent with, the declared error not encoded again', async () => {
    const { attempts } = made();
    const serving = unaryServing(spec, () => Promise.resolve(declared('nope')));
    attempts.start(
      invoked({ payload: new Uint8Array() }),
      handler((ctx, start) => serving.run(ctx, start)),
    );
    await attempts.finishedWake.wait();
    const first = attempts.dueResults();
    attempts.acknowledged(REF, { accepted: false, retry: true });
    attempts.retryDue(100);
    expect(attempts.dueResults()).toEqual(first);
    expect(first).toHaveLength(1);
    expect(encoded.count).toBe(1);
  });
});
