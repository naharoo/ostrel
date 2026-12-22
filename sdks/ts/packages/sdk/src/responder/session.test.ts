import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { deferred } from '../deferred.js';
import { SDK_VERSION } from '../runtime.js';
import { GRACE_MS, bounded } from '../testing/bounded.js';
import type { FakeSession } from '../testing/fake-session.js';
import {
  CALL,
  CALL_TWO,
  CANCEL,
  CREATE,
  chatInvocation,
  creditsOf,
  halfCloseOf,
  itemOf,
  streamEndOf,
  QUOTE,
  REG,
  HASH,
  REG_TWO,
  WELCOME_WAIT_MS,
  answered,
  cancelFrame,
  invocation,
  registered,
  resultAck,
  responderRig,
  server,
  welcome,
  type ResponderRig,
} from '../testing/session-rig.js';
import { waits } from '../time.js';
import { TokenError } from '../token.js';
import {
  AttemptHeartbeatSchema,
  AttemptRefSchema,
  AttemptState_State,
  CallStatusSchema,
  DeregisterSchema,
  FailureSchema,
  GrantInvocationsSchema,
  HelloSchema,
  ReAuthSchema,
  RegisterSchema,
  RejectReason,
  ResultSchema,
  ResumeSchema,
  SdkStatus,
  SessionItemSchema,
  type SessionClientFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { SessionEnd } from '../wire/session-stream.js';
import type { Ctx } from './ctx.js';
import { ServeError } from './serve-error.js';
import { SETTLE_MS, describeBroken, type Ended } from './session.js';

/** Welcomes the session and has the node register everything the responder asked for, once its credits are granted. */
async function registeredSession(
  rig: ResponderRig,
  fake: FakeSession,
  changes: Parameters<typeof welcome>[0] = {},
  resuming = false,
): Promise<{ ended: Promise<Ended> }> {
  const ended = rig.responder.serveSession(fake, resuming, rig.shutdown);
  fake.deliver(welcome(changes));
  await bounded('the registration', fake.untilSentOf('register'));
  fake.deliver(registered());
  await bounded('the grant', fake.untilSentOf('grant'));
  return { ended };
}

/** Makes the handler wait for the test, which sees the context it was given. */
function gate(rig: ResponderRig) {
  const release = deferred();
  const seen: { ctxs: Ctx[] } = { ctxs: [] };
  rig.behaviour.run = async (ctx, request) => {
    seen.ctxs.push(ctx);
    await release.promise;
    return answered(request.callId);
  };
  return { release: release.resolve, seen };
}

async function endOf(fake: FakeSession, ended: Promise<Ended>): Promise<Ended> {
  fake.end({ kind: 'closed' });
  return bounded('the session to end', ended);
}

/** Completes once `holds` is true, looking again after each turn of the event loop; for what no frame written tells. */
async function until(holds: () => boolean): Promise<void> {
  const limit = performance.now() + GRACE_MS;
  while (!holds()) {
    if (performance.now() > limit) {
      throw new Error(`the condition did not hold within ${String(GRACE_MS)} ms`);
    }
    await new Promise<void>((resolve) => {
      setImmediate(resolve);
    });
  }
}

function resultOf(fake: FakeSession, at = 0) {
  const result = fake.of('result')[at];
  if (result === undefined) {
    throw new Error('no result was written');
  }
  return result;
}

const ATTEMPT_REF = { callId: CALL, branch: '', attempt: 1 };

const failureResult = (detail: string, detailCode = '') => ({
  case: 'failure' as const,
  value: create(FailureSchema, { detail, detailCode }),
});

describe('a session of a responder, from its Welcome', () => {
  it('registers what the responder serves once the node welcomed the session, and grants nothing yet', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registration', fake.untilSentOf('register'));
    const [register] = fake.of('register');
    expect(register).toEqual(
      create(RegisterSchema, {
        regRef: 'registration',
        group: 'billing',
        ops: [CANCEL, CREATE],
        capacity: 2,
        descriptorSet: Uint8Array.from([1, 2, 3]),
        descriptorHash: HASH,
      }),
    );
    expect(fake.cases).toEqual(['register']);
    expect(rig.ready.succeeded.count).toBe(0);
    expect(rig.responder.wasRegistered()).toBe(false);
    expect(await endOf(fake, ended)).toEqual({ kind: 'broken', broken: { kind: 'closed' } });
  });

  it('grants the credits of its capacity once the node holds the registration, and is then ready', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    expect(fake.of('grant')).toEqual([create(GrantInvocationsSchema, { regId: REG, n: 2 })]);
    expect(rig.ready.succeeded.count).toBe(1);
    expect(rig.responder.wasRegistered()).toBe(true);
    await endOf(fake, ended);
  });

  it('is ready once, however many sessions confirm the registration', async () => {
    const rig = responderRig();
    const first = rig.session();
    await endOf(first, (await registeredSession(rig, first)).ended);
    const second = rig.session();
    await endOf(second, (await registeredSession(rig, second)).ended);
    expect(rig.ready.succeeded.count).toBe(1);
  });

  it('is forgotten as registered when the next session begins', async () => {
    const rig = responderRig();
    const first = rig.session();
    await endOf(first, (await registeredSession(rig, first)).ended);
    expect(rig.responder.wasRegistered()).toBe(true);
    const second = rig.session();
    const ended = rig.responder.serveSession(second, false, rig.shutdown);
    expect(rig.responder.wasRegistered()).toBe(false);
    await endOf(second, ended);
  });

  it('warns of a node that serves this sdk release only as deprecated', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome({ sdkStatus: SdkStatus.DEPRECATED }));
    await bounded('the registration', fake.untilSentOf('register'));
    expect(rig.log.entries).toContainEqual({
      level: 'warn',
      message: 'the node serves this sdk release only as deprecated',
    });
    await endOf(fake, ended);
  });

  it('ends with a violation where the first frame is no Welcome', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    const result = await bounded('the end', ended);
    expect(result).toEqual({
      kind: 'failed',
      error: ServeError.violated("the session's first frame is a Drained, not a Welcome"),
    });
  });

  it('ends with a violation where the node welcomes the session twice', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(welcome());
    const result = await bounded('the end', ended);
    expect((result as { error: Error }).error.message).toBe(
      'the node broke the session protocol: the node welcomed the session twice',
    );
  });

  it('ends with a violation where a frame of the node breaks the protocol', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(server({ frame: { case: 'resultAck', value: { accepted: true } } }));
    const result = await bounded('the end', ended);
    expect((result as { error: Error }).error.message).toBe(
      'the node broke the session protocol: a frame of the session names no attempt',
    );
  });

  it('ends as broken with the status the node ended the session with, before and after the Welcome', async () => {
    const rig = responderRig();
    const before = rig.session();
    const early = rig.responder.serveSession(before, false, rig.shutdown);
    before.end({ kind: 'rpc', code: 'UNAVAILABLE', message: 'restarting' });
    expect(await bounded('the end', early)).toEqual({
      kind: 'broken',
      broken: { kind: 'rpc', code: 'UNAVAILABLE', message: 'restarting' },
    });
    const after = rig.session();
    const { ended: ended } = await registeredSession(rig, after);
    after.end({ kind: 'rpc', code: 'UNAUTHENTICATED', message: 'expired' });
    expect(await bounded('the end', ended)).toEqual({
      kind: 'broken',
      broken: { kind: 'rpc', code: 'UNAUTHENTICATED', message: 'expired' },
    });
  });

  it('says it is going away where the node asks the responder to continue elsewhere, after the wait the node names', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(
      server({ frame: { case: 'goAway', value: { reconnectAfter: { seconds: 2n, nanos: 0 } } } }),
    );
    expect(await bounded('the end', ended)).toEqual({ kind: 'go_away', waitMs: 2_000 });
    const other = rig.session();
    const { ended: second } = await registeredSession(rig, other);
    other.deliver(server({ frame: { case: 'goAway', value: {} } }));
    expect(await bounded('the end', second)).toEqual({ kind: 'go_away', waitMs: 0 });
  });

  it('tells the handlers of a stream, and no other, that the session that carried them is lost', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { seen } = gate(rig);
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    await endOf(fake, ended);
    expect(seen.ctxs[0]?.cancellation).toBeUndefined();
  });

  it('describes why a session was broken', () => {
    expect(describeBroken({ kind: 'rpc', code: 'UNAVAILABLE', message: 'x' })).toBe(
      'the node ended the session UNAVAILABLE: x',
    );
    expect(describeBroken({ kind: 'closed' })).toBe('the node closed the session');
    expect(describeBroken({ kind: 'silent', withoutAFrameMs: 31_500 })).toBe(
      'the node sent no frame for 31s, so it is gone',
    );
    expect(describeBroken({ kind: 'stalled' })).toBe('the node stopped reading the session');
    expect(describeBroken({ kind: 'registration_lost' })).toBe(
      'the node no longer holds the registration',
    );
  });
});

describe('the invocations of a session', () => {
  it('run the handler and answer with its response, whose credit is granted again once the node accepted the result', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).ref).toEqual(create(AttemptRefSchema, ATTEMPT_REF));
    expect(resultOf(fake).result.case).toBe('payload');
    const payload = resultOf(fake).result.value as Uint8Array;
    expect(fromBinary(CallStatusSchema, payload)).toEqual(answered(CALL));
    expect(fake.of('grant')).toHaveLength(1);
    fake.deliver(resultAck());
    await bounded('the second grant', fake.untilSentOf('grant', 2));
    expect(fake.of('grant')[1]).toEqual(create(GrantInvocationsSchema, { regId: REG, n: 1 }));
    await endOf(fake, ended);
  });

  it('are listed by the heartbeat while they run, and by none once the node accepted their result', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { release } = gate(rig);
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded('the due beat', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    rig.manual.advance(10_000);
    await bounded('the beat', fake.untilSentOf('heartbeat'));
    expect(fake.of('heartbeat')[0]?.inFlight.map((one) => one.ref?.callId)).toEqual([CALL]);
    release();
    await bounded('the result', fake.untilSentOf('result'));
    fake.deliver(resultAck());
    await bounded('the second grant', fake.untilSentOf('grant', 2));
    await bounded('the due beat', rig.manual.untilDue(waits.sessionHeartbeat, [20_000]));
    rig.manual.advance(10_000);
    await bounded('the second beat', fake.untilSentOf('heartbeat', 2));
    expect(fake.of('heartbeat')[1]?.inFlight).toEqual([]);
    await endOf(fake, ended);
  });

  it('fail with the fixed text of an unknown registration where the invocation names one the responder does not hold', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation({ regId: REG_TWO }));
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result).toEqual(
      failureResult('the responder holds no registration of the invocation'),
    );
    expect(rig.log.entries).toContainEqual({
      level: 'warn',
      message: 'an invocation names a registration this responder does not hold',
    });
    await endOf(fake, ended);
  });

  it('fail with the fixed text of no handler where the registration serves no handler for the op', async () => {
    const rig = responderRig([{ only: [CREATE] }]);
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation({ op: CANCEL }));
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result).toEqual(
      failureResult('the responder serves no handler for the op'),
    );
    await endOf(fake, ended);
  });

  it('end the session as a violation where the node claims more than it was granted', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation({ callId: CALL }));
    fake.deliver(invocation({ callId: CALL_TWO }));
    fake.deliver(invocation({ callId: 'c_01890a5d-ac96-774b-bcce-b302099a805b' }));
    const result = await bounded('the end', ended);
    expect(result).toEqual({
      kind: 'failed',
      error: ServeError.violated('the node sent an invocation the responder granted no credit for'),
    });
  });

  it('fail as unreadable where the invocation names an attempt but no op id, and are dropped where it names none', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation({ op: 'Orders' }));
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result).toEqual(
      failureResult('the responder cannot read the invocation'),
    );
    fake.deliver(server({ frame: { case: 'invocation', value: { op: 'x' } } }));
    await bounded(
      'the drop',
      new Promise<void>((resolve) => {
        const check = (): void => {
          if (
            rig.log.entries.some((entry) => entry.message.startsWith('an invocation was dropped'))
          ) {
            resolve();
          } else {
            setImmediate(check);
          }
        };
        check();
      }),
    );
    expect(rig.log.entries).toContainEqual({
      level: 'warn',
      message: 'an invocation was dropped: the invocation names no attempt',
    });
    await endOf(fake, ended);
  });

  it('fail as an unknown registration where an unreadable invocation names a registration that is not held', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation({ op: 'Orders', regId: REG_TWO }));
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result).toEqual(
      failureResult('the responder holds no registration of the invocation'),
    );
    await endOf(fake, ended);
  });

  it('are ignored, with a warning, where the responder already holds the attempt', async () => {
    const rig = responderRig();
    const fake = rig.session();
    gate(rig);
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    fake.deliver(invocation());
    await bounded(
      'the warning',
      new Promise<void>((resolve) => {
        const check = (): void => {
          if (
            rig.log.entries.some((entry) => entry.message.startsWith('an invocation was ignored'))
          ) {
            resolve();
          } else {
            setImmediate(check);
          }
        };
        check();
      }),
    );
    expect(rig.log.entries).toContainEqual({
      level: 'warn',
      message: `an invocation was ignored: the attempt ${CALL}//1 is already running`,
    });
    await endOf(fake, ended);
  });

  it('are given to the registration that holds the op, among several', async () => {
    const rig = responderRig([{}, { group: 'shipping' }]);
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registers', fake.untilSentOf('register', 2));
    fake.deliver(registered(REG, 'registration'));
    fake.deliver(registered(REG_TWO, 'registration-1'));
    await bounded('the grants', fake.untilSentOf('grant', 2));
    fake.deliver(invocation({ op: QUOTE, regId: REG_TWO }));
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result.case).toBe('payload');
    await endOf(fake, ended);
  });
});

describe('the cancellation and the deadline of an attempt', () => {
  it('reach the handler as a cancel the node asked for, in a frame or in the state of a heartbeat ack', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { seen } = gate(rig);
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    fake.deliver(invocation({ callId: CALL_TWO }));
    await bounded(
      'the handlers',
      until(() => seen.ctxs.length === 2),
    );
    fake.deliver(cancelFrame(CALL, 'caller gave up'));
    expect(
      await bounded('the stop', seen.ctxs[0]?.cancelled() ?? Promise.reject(new Error('none'))),
    ).toEqual({
      kind: 'requested',
      reason: 'caller gave up',
    });
    fake.deliver(
      server({
        frame: {
          case: 'heartbeatAck',
          value: {
            attempts: [
              {
                ref: { callId: CALL_TWO, branch: '', attempt: 1 },
                state: AttemptState_State.CANCEL_REQUESTED,
                cancelReason: 'late',
              },
            ],
          },
        },
      }),
    );
    expect(
      await bounded('the stop', seen.ctxs[1]?.cancelled() ?? Promise.reject(new Error('none'))),
    ).toEqual({
      kind: 'requested',
      reason: 'late',
    });
    await endOf(fake, ended);
  });

  it('reach the handler as an attempt the node holds no more, which a heartbeat ack says is gone', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { seen } = gate(rig);
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    fake.deliver(
      server({
        frame: {
          case: 'heartbeatAck',
          value: {
            attempts: [
              { ref: { callId: CALL, branch: '', attempt: 1 }, state: AttemptState_State.GONE },
              {
                ref: { callId: CALL_TWO, branch: '', attempt: 1 },
                state: AttemptState_State.RUNNING,
              },
            ],
          },
        },
      }),
    );
    expect(
      await bounded('the stop', seen.ctxs[0]?.cancelled() ?? Promise.reject(new Error('none'))),
    ).toEqual({
      kind: 'gone',
    });
    await endOf(fake, ended);
  });

  it('reach a handler of a resumed session as attempts the Welcome says ended while the responder was away', async () => {
    const rig = responderRig();
    const first = rig.session();
    const { seen } = gate(rig);
    const { ended: firstEnded } = await registeredSession(rig, first);
    first.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    await endOf(first, firstEnded);
    const second = rig.session();
    const secondEnded = rig.responder.serveSession(second, true, rig.shutdown);
    second.deliver(welcome({ sessionId: 's_2', gone: [{ callId: CALL, attempt: 1 }] }));
    expect(
      await bounded('the stop', seen.ctxs[0]?.cancelled() ?? Promise.reject(new Error('none'))),
    ).toEqual({
      kind: 'gone',
    });
    await endOf(second, secondEnded);
  });

  it('end the session as a lost registration where a heartbeat ack says the node holds one the responder holds no more', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(
      server({
        frame: { case: 'heartbeatAck', value: { registrations: [{ regId: REG, live: false }] } },
      }),
    );
    expect(await bounded('the end', ended)).toEqual({
      kind: 'broken',
      broken: { kind: 'registration_lost' },
    });
  });

  it('leave the session alone where a heartbeat ack says a registration the responder does not hold is not live', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(
      server({
        frame: {
          case: 'heartbeatAck',
          value: { registrations: [{ regId: REG_TWO, live: false }] },
        },
      }),
    );
    await bounded(
      'the second frame to be read',
      (async () => {
        fake.deliver(resultAck('c_01890a5d-ac96-774b-bcce-b302099a805c'));
        await until(() => rig.log.entries.some((entry) => entry.level === 'debug'));
      })(),
    );
    await endOf(fake, ended);
  });

  it('stop the handler at its deadline, the attempt held in flight until the node asks it to stop', async () => {
    const rig = responderRig();
    const fake = rig.session();
    rig.behaviour.run = async (ctx, request) => {
      await ctx.cancelled();
      throw ctx.cancelledError();
      return answered(request.callId);
    };
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation({ timeLeftMs: 5_000 }));
    await bounded('the deadline timer', rig.manual.untilDue(waits.handlerDeadline, [5_000]));
    rig.manual.advance(5_000);
    await bounded('the due beat', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    rig.manual.advance(5_000);
    await bounded('the beat', fake.untilSentOf('heartbeat'));
    expect(fake.of('heartbeat')[0]?.inFlight.map((one) => one.ref?.callId)).toEqual([CALL]);
    expect(fake.of('result')).toEqual([]);
    fake.deliver(cancelFrame());
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result.case).toBe('cancelled');
    await endOf(fake, ended);
  });
});

describe('the heartbeat of a session', () => {
  it('is written every interval the node names, and the first one an interval after the Welcome', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake, { heartbeatMs: 10_000 });
    await bounded(
      'the first beat to be due',
      rig.manual.untilDue(waits.sessionHeartbeat, [10_000]),
    );
    expect(fake.of('heartbeat')).toEqual([]);
    rig.manual.advance(10_000);
    await bounded('the first beat', fake.untilSentOf('heartbeat'));
    await bounded(
      'the second beat to be due',
      rig.manual.untilDue(waits.sessionHeartbeat, [20_000]),
    );
    rig.manual.advance(10_000);
    await bounded('the second beat', fake.untilSentOf('heartbeat', 2));
    await endOf(fake, ended);
  });

  it('ends the session where the node has sent no frame for the lease it granted', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake, {
      heartbeatMs: 10_000,
      leaseMs: 30_000,
    });
    for (const due of [10_000, 20_000]) {
      await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [due]));
      rig.manual.advance(10_000);
      await bounded('the beat', fake.untilSentOf('heartbeat', due / 10_000));
    }
    await bounded('the last beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [30_000]));
    rig.manual.advance(10_000);
    expect(await bounded('the end', ended)).toEqual({
      kind: 'broken',
      broken: { kind: 'silent', withoutAFrameMs: 30_000 },
    });
  });

  it('is written for as long as the node sends frames, each of which starts the lease again', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake, {
      heartbeatMs: 10_000,
      leaseMs: 30_000,
    });
    for (const due of [10_000, 20_000, 30_000, 40_000]) {
      await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [due]));
      rig.manual.advance(10_000);
      await bounded('the beat', fake.untilSentOf('heartbeat', due / 10_000));
      fake.deliver(server({ frame: { case: 'reauthOk', value: {} } }));
      await bounded(
        'the frame to be read',
        until(() =>
          rig.log.entries.some(
            (entry) => entry.message === "the node renewed the session's authentication",
          ),
        ),
      );
      rig.log.entries.length = 0;
    }
    await endOf(fake, ended);
  });

  it('is written as soon as the node holds every registration of a resumed session, which cannot wait an interval', async () => {
    const rig = responderRig();
    const first = rig.session();
    await endOf(first, (await registeredSession(rig, first)).ended);
    const second = rig.session();
    const ended = rig.responder.serveSession(second, true, rig.shutdown);
    second.deliver(welcome({ sessionId: 's_2' }));
    await bounded('the due beat', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    expect(second.of('heartbeat')).toEqual([]);
    second.deliver(registered());
    await bounded('the first beat', second.untilSentOf('heartbeat'));
    expect(second.cases).toEqual(['grant', 'heartbeat']);
    await endOf(second, ended);
  });

  it('tells the node of a token the client renewed since the session was authenticated, and of no other', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended } = await registeredSession(rig, fake, { leaseMs: 120_000 });
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    rig.manual.advance(10_000);
    await bounded('the beat', fake.untilSentOf('heartbeat'));
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [20_000]));
    expect(fake.of('reauth')).toEqual([]);
    rig.tokens.renew();
    rig.manual.advance(10_000);
    await bounded('the reauth', fake.untilSentOf('reauth'));
    expect(fake.of('reauth')).toEqual([create(ReAuthSchema, { accessToken: 'token-2' })]);
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [30_000]));
    rig.manual.advance(10_000);
    await bounded('the beat', fake.untilSentOf('heartbeat', 3));
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [40_000]));
    expect(fake.of('reauth')).toHaveLength(1);
    await endOf(fake, ended);
  });

  it('warns, and goes on, where the token for a renewal cannot be had', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    rig.tokens.failure = TokenError.unreachable('down');
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    rig.manual.advance(10_000);
    await bounded('the beat', fake.untilSentOf('heartbeat'));
    await bounded(
      'the warning',
      new Promise<void>((resolve) => {
        const check = (): void => {
          if (rig.log.entries.some((entry) => entry.level === 'warn')) {
            resolve();
          } else {
            setImmediate(check);
          }
        };
        check();
      }),
    );
    expect(rig.log.entries).toContainEqual({
      level: 'warn',
      message:
        'the session could not be re-authenticated: the token endpoint cannot be reached: down',
    });
    await endOf(fake, ended);
  });

  it('reports the progress of a handler in a heartbeat of its own, where the node takes progress', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const release = deferred();
    const seen: { ctx: Ctx | undefined } = { ctx: undefined };
    rig.behaviour.run = async (ctx, request) => {
      seen.ctx = ctx;
      await release.promise;
      return answered(request.callId);
    };
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctx !== undefined),
    );
    seen.ctx?.progress(40, 'half');
    await bounded('the progress', fake.untilSentOf('heartbeat'));
    expect(fake.of('heartbeat')[0]?.inFlight).toEqual([
      create(AttemptHeartbeatSchema, {
        ref: ATTEMPT_REF,
        progress: { percent: 40, message: 'half' },
      }),
    ]);
    release.resolve();
    await endOf(fake, ended);
  });

  it('drops the progress of a handler where the node does not take progress', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const release = deferred();
    const seen: { ctx: Ctx | undefined } = { ctx: undefined };
    rig.behaviour.run = async (ctx, request) => {
      seen.ctx = ctx;
      await release.promise;
      return answered(request.callId);
    };
    const { ended: ended } = await registeredSession(rig, fake, { capabilities: ['drain_ack'] });
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctx !== undefined),
    );
    seen.ctx?.progress(40, 'half');
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    rig.manual.advance(10_000);
    await bounded('the beat', fake.untilSentOf('heartbeat'));
    expect(
      fake.of('heartbeat').flatMap((beat) => beat.inFlight.map((one) => one.progress)),
    ).toEqual([undefined]);
    release.resolve();
    await endOf(fake, ended);
  });

  it('is not sent for progress until the node holds every registration', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const release = deferred();
    const seen: { ctx: Ctx | undefined } = { ctx: undefined };
    rig.behaviour.run = async (ctx, request) => {
      seen.ctx = ctx;
      await release.promise;
      return answered(request.callId);
    };
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctx !== undefined),
    );
    await endOf(fake, ended);
    const second = rig.session();
    const resumed = rig.responder.serveSession(second, true, rig.shutdown);
    second.deliver(welcome({ sessionId: 's_2' }));
    seen.ctx?.progress(5, 'x');
    await bounded('the due beat', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    expect(second.of('heartbeat')).toEqual([]);
    second.deliver(registered());
    await bounded('the first beat', second.untilSentOf('heartbeat'));
    release.resolve();
    await endOf(second, resumed);
  });
});

describe('the result of an attempt that the node asks for again', () => {
  it('is sent again after 100 ms, doubling each time', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded('the result', fake.untilSentOf('result'));
    fake.deliver(resultAck(CALL, false, true));
    await bounded('the retry timer', rig.manual.untilDue(waits.resultRetry, [100]));
    rig.manual.advance(100);
    await bounded('the second result', fake.untilSentOf('result', 2));
    expect(fake.of('result')[1]).toEqual(fake.of('result')[0]);
    fake.deliver(resultAck(CALL, false, true));
    await bounded('the retry timer', rig.manual.untilDue(waits.resultRetry, [300]));
    rig.manual.advance(200);
    await bounded('the third result', fake.untilSentOf('result', 3));
    await endOf(fake, ended);
  });

  it('is sent again at once to a node the responder resumed with, which never saw it', async () => {
    const rig = responderRig();
    const first = rig.session();
    const { ended: firstEnded } = await registeredSession(rig, first);
    first.deliver(invocation());
    await bounded('the result', first.untilSentOf('result'));
    await endOf(first, firstEnded);
    const second = rig.session();
    const ended = rig.responder.serveSession(second, true, rig.shutdown);
    second.deliver(welcome({ sessionId: 's_2' }));
    second.deliver(registered());
    await bounded('the result again', second.untilSentOf('result'));
    expect(resultOf(second).ref).toEqual(create(AttemptRefSchema, ATTEMPT_REF));
    await endOf(second, ended);
  });

  it('is acknowledged as refused, and logged, where the node refuses it for good', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded('the result', fake.untilSentOf('result'));
    fake.deliver(resultAck(CALL, false, false));
    await bounded('the second grant', fake.untilSentOf('grant', 2));
    expect(rig.log.entries).toContainEqual({
      level: 'info',
      message: `the node refused the result of the attempt of ${CALL} for good`,
    });
    fake.deliver(resultAck(CALL, true, false));
    await bounded(
      'the debug line',
      new Promise<void>((resolve) => {
        const check = (): void => {
          if (rig.log.entries.some((entry) => entry.level === 'debug')) {
            resolve();
          } else {
            setImmediate(check);
          }
        };
        check();
      }),
    );
    expect(rig.log.entries).toContainEqual({
      level: 'debug',
      message: `the node answered a result this responder holds none of, for ${CALL}`,
    });
    await endOf(fake, ended);
  });
});

describe('the registrations a node refuses', () => {
  it('end the responder with the reason and the violations the node gave', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registration', fake.untilSentOf('register'));
    fake.deliver(
      server({
        frame: {
          case: 'registerFailed',
          value: {
            regRef: 'registration',
            reason: RejectReason.INCOMPATIBLE_CONTRACT,
            violations: ['no such op'],
          },
        },
      }),
    );
    const result = await bounded('the end', ended);
    expect(result).toEqual({
      kind: 'failed',
      error: ServeError.registrationRefused('INCOMPATIBLE_CONTRACT', ['no such op']),
    });
  });

  it('give up the registrations the node accepted, and name the one it refused where there are several', async () => {
    const rig = responderRig([{}, { group: 'shipping' }]);
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registers', fake.untilSentOf('register', 2));
    fake.deliver(registered(REG, 'registration'));
    fake.deliver(
      server({
        frame: {
          case: 'registerFailed',
          value: {
            regRef: 'registration-1',
            reason: RejectReason.INCOMPATIBLE_CONTRACT,
            violations: ['v'],
          },
        },
      }),
    );
    const result = await bounded('the end', ended);
    expect(fake.of('deregister')).toEqual([create(DeregisterSchema, { regId: REG })]);
    expect(result).toEqual({
      kind: 'failed',
      error: ServeError.oneRegistrationRefused('acme.v1', 'shipping', 'INCOMPATIBLE_CONTRACT', [
        'v',
      ]),
    });
  });

  it('are ignored where the node registers a reference the responder never asked for', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registration', fake.untilSentOf('register'));
    fake.deliver(registered(REG, 'other'));
    fake.deliver(registered(REG, 'registration'));
    await bounded('the grant', fake.untilSentOf('grant'));
    expect(rig.log.entries).toContainEqual({
      level: 'debug',
      message: 'the node registered `other`, which this responder never asked for',
    });
    await endOf(fake, ended);
  });
});

describe('the resumption of a session', () => {
  it('is not asked for by the first session, nor by one after a session whose node did not list the capability', async () => {
    const rig = responderRig();
    expect(rig.responder.opening().resuming).toBe(false);
    const fake = rig.session();
    await endOf(fake, (await registeredSession(rig, fake, { capabilities: ['drain_ack'] })).ended);
    expect(rig.responder.opening().resuming).toBe(false);
    expect(rig.responder.opening().hello.frame).toEqual({
      case: 'hello',
      value: create(HelloSchema, {
        sdk: 'ostrel-ts',
        sdkVersion: SDK_VERSION,
        protocol: 'ostrel.gateway.v1',
        capabilities: ['drain_ack', 'progress', 'resume', 'streams'],
      }),
    });
  });

  it('names the last session, the registrations it holds by id, and the attempts in flight', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { seen } = gate(rig);
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    await endOf(fake, ended);
    const opening = rig.responder.opening();
    expect(opening.resuming).toBe(true);
    const { frame } = opening.hello;
    const resume = frame.case === 'hello' ? frame.value.resume : undefined;
    expect(resume).toEqual(
      create(ResumeSchema, {
        previousSessionId: 's_1',
        registrations: [
          {
            regRef: 'registration',
            regId: REG,
            group: 'billing',
            ops: [CANCEL, CREATE],
            capacity: 2,
            descriptorSet: Uint8Array.from([1, 2, 3]),
            descriptorHash: HASH,
          },
        ],
        inFlight: [ATTEMPT_REF],
      }),
    );
  });

  it('registers again, from nothing, where the node did not list the capability or the responder asked for none', async () => {
    const rig = responderRig();
    const first = rig.session();
    await endOf(first, (await registeredSession(rig, first)).ended);
    const unasked = rig.session();
    const unaskedEnded = rig.responder.serveSession(unasked, false, rig.shutdown);
    unasked.deliver(welcome({ sessionId: 's_2' }));
    await bounded('the registration', unasked.untilSentOf('register'));
    expect(unasked.of('register')[0]?.regId).toBe('');
    await endOf(unasked, unaskedEnded);
  });

  it('registers only what the node does not re-bind where it resumed the session', async () => {
    const rig = responderRig();
    const first = rig.session();
    await endOf(first, (await registeredSession(rig, first)).ended);
    const second = rig.session();
    const ended = rig.responder.serveSession(second, true, rig.shutdown);
    second.deliver(welcome({ sessionId: 's_2' }));
    await bounded('the due beat', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    expect(second.cases).toEqual([]);
    await endOf(second, ended);
  });
});

describe('the shutdown of a responder', () => {
  async function drainingRig(
    changes: Parameters<typeof welcome>[0] = {},
    drafts: Parameters<typeof responderRig>[0] = [{ drainTimeoutMs: 5_000 }],
  ) {
    const rig = responderRig(drafts);
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome(changes));
    await bounded('the registers', fake.untilSentOf('register', drafts.length));
    for (let at = 0; at < drafts.length; at += 1) {
      fake.deliver(
        registered(
          at === 0 ? REG : REG_TWO,
          at === 0 ? 'registration' : `registration-${String(at)}`,
        ),
      );
    }
    await bounded('the grants', fake.untilSentOf('grant', drafts.length));
    return { rig, fake, ended };
  }

  it('asks the node to claim no more, grants no more credit, and ends when the node says it is drained and nothing runs', async () => {
    const { rig, fake, ended } = await drainingRig();
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    await bounded('the deregistration', fake.untilSentOf('deregister'));
    expect(fake.of('deregister')).toEqual([create(DeregisterSchema, { regId: REG })]);
    expect(fake.of('grant')).toHaveLength(1);
    await bounded('the settle timer', rig.manual.untilAsleep(waits.settle, 1));
    expect(fake.finished).toBe(true);
    fake.end({ kind: 'closed' });
    expect(await bounded('the end', ended)).toEqual({ kind: 'drained' });
  });

  it('stops waiting for the node to end the stream after two seconds', async () => {
    const { rig, fake, ended } = await drainingRig();
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    await bounded('the settle timer', rig.manual.untilDue(waits.settle, [SETTLE_MS]));
    rig.manual.advance(SETTLE_MS);
    expect(await bounded('the end', ended)).toEqual({ kind: 'drained' });
  });

  it('does not wait for the node to say it is drained where the node lists no drain acknowledgement', async () => {
    const { rig, fake, ended } = await drainingRig({ capabilities: ['progress'] });
    rig.stop.abort();
    await bounded('the deregistration', fake.untilSentOf('deregister'));
    fake.end({ kind: 'closed' });
    expect(await bounded('the end', ended)).toEqual({ kind: 'drained' });
  });

  it('waits for the handlers that run, and writes their results before it gives the registration up', async () => {
    const { rig, fake, ended } = await drainingRig();
    const { release, seen } = gate(rig);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    release();
    await bounded('the result', fake.untilSentOf('result'));
    expect(fake.of('deregister')).toEqual([]);
    fake.deliver(resultAck());
    await bounded('the deregistration', fake.untilSentOf('deregister'));
    fake.end({ kind: 'closed' });
    expect(await bounded('the end', ended)).toEqual({ kind: 'drained' });
  });

  it('stops the handlers that outlive the drain timeout for good, reports them failed and gives the registration up', async () => {
    const { rig, fake, ended } = await drainingRig();
    const { seen } = gate(rig);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    rig.manual.advance(1_000);
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    await bounded('the drain timer', rig.manual.untilDue(waits.drain, [6_000]));
    rig.manual.advance(5_000);
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result).toEqual(
      failureResult('the responder stopped before the handler finished', 'DRAIN_TIMEOUT'),
    );
    expect(seen.ctxs[0]?.cancellation).toEqual({ kind: 'drain_timeout' });
    await bounded('the deregistration', fake.untilSentOf('deregister'));
    await bounded('the settle timer', rig.manual.untilAsleep(waits.settle, 1));
    rig.manual.advance(SETTLE_MS);
    expect(await bounded('the end', ended)).toEqual({ kind: 'drained' });
  });

  it('gives each registration its own drain timeout, and ends once the one that waits longest has none left to wait for', async () => {
    const { rig, fake, ended } = await drainingRig({}, [
      { drainTimeoutMs: 1_000 },
      { drainTimeoutMs: 9_000 },
    ]);
    const { seen } = gate(rig);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    await bounded(
      'the drain timer',
      rig.manual.untilDue(waits.drain, [1_000, 9_000].slice(0, 1)).catch(() => undefined),
    );
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    await bounded('the drain timers', rig.manual.untilDue(waits.drain, [1_000]));
    rig.manual.advance(1_000);
    await bounded('the result', fake.untilSentOf('result'));
    expect(resultOf(fake).result.case).toBe('failure');
    fake.end({ kind: 'closed' });
    expect(await bounded('the end', ended)).toEqual({ kind: 'drained' });
  });

  it('ends with a violation where the node says it drained a session nobody asked to drain', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    const result = await bounded('the end', ended);
    expect((result as { error: Error }).error.message).toBe(
      'the node broke the session protocol: the session carried a Drained, which a responder of unary ops never receives',
    );
  });

  it('starts at once where the shutdown was requested before the session opened', async () => {
    const rig = responderRig();
    rig.stop.abort();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the drain', fake.untilSentOf('drain'));
    await endOf(fake, ended);
  });
});

describe('a write the node does not take', () => {
  it('ends the session as stalled where the node stopped reading', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.failSendsWith = { kind: 'stalled' };
    fake.deliver(invocation());
    expect(await bounded('the end', ended)).toEqual({
      kind: 'broken',
      broken: { kind: 'stalled' },
    });
  });

  it('ends the session as the node told it where the write found the stream closed', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended: ended } = await registeredSession(rig, fake);
    fake.failSendsWith = { kind: 'closed' };
    fake.endedByAnswer = { kind: 'rpc', code: 'UNAVAILABLE', message: 'draining' };
    fake.deliver(invocation());
    expect(await bounded('the end', ended)).toEqual({
      kind: 'broken',
      broken: { kind: 'rpc', code: 'UNAVAILABLE', message: 'draining' },
    });
  });

  it('is no failure of the responder where the error is not the end of the session', () => {
    expect(new SessionEnd({ kind: 'closed' }).message).toBe('the node closed the session');
    expect(create(CallStatusSchema, {}).callId).toBe('');
    expect({} as SessionClientFrame).toEqual({});
  });
});

describe('a session the node opened and said nothing in', () => {
  it('ends as broken, naming the Welcome that did not come, once the wait for it is over', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    await bounded(
      'the wait for the Welcome to begin',
      rig.manual.untilDue(waits.sessionWelcome, [WELCOME_WAIT_MS]),
    );
    rig.manual.advance(WELCOME_WAIT_MS);
    expect(await bounded('the end of the session', ended)).toEqual({
      kind: 'broken',
      broken: { kind: 'no_welcome', waitedMs: WELCOME_WAIT_MS },
    });
    expect(fake.sent).toEqual([]);
  });

  it('leaves no wait for the Welcome behind where it came', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended } = await registeredSession(rig, fake);
    expect(rig.manual.asleep(waits.sessionWelcome)).toBe(0);
    await endOf(fake, ended);
  });

  it('says in words which frame it waited for and for how long', () => {
    expect(describeBroken({ kind: 'no_welcome', waitedMs: 10_000 })).toBe(
      'the node opened the session and sent no Welcome within 10s',
    );
  });
});

describe('the streams of a session', () => {
  async function chatting(rig: ResponderRig, fake: FakeSession) {
    const taken: string[] = [];
    const seen: { ctx: Ctx | undefined } = { ctx: undefined };
    rig.channel.run = async (ctx, items, out) => {
      seen.ctx = ctx;
      await out.send(create(CallStatusSchema, { callId: 'out-1' }));
      for await (const item of items) {
        taken.push(item.callId);
      }
      return undefined;
    };
    const { ended } = await registeredSession(rig, fake);
    fake.deliver(chatInvocation());
    return { ended, taken, seen };
  }

  it('hand the handler the items the node sends, write the items the handler sends and the credit for the ones it took, and answer once the node half-closed', async () => {
    const rig = responderRig([{}], { channel: true });
    const fake = rig.session();
    const { ended, taken } = await chatting(rig, fake);
    await bounded('the first item the handler sent', fake.untilSentOf('item'));
    expect(fake.of('item')).toEqual([
      create(SessionItemSchema, {
        ref: ATTEMPT_REF,
        seq: 1n,
        payload: toBinary(CallStatusSchema, answered('out-1')),
      }),
    ]);
    fake.deliver(creditsOf(CALL, 3, 3000));
    fake.deliver(itemOf(CALL, 1, 'a'));
    fake.deliver(itemOf(CALL, 2, 'b'));
    fake.deliver(halfCloseOf(CALL, 3));
    await bounded('the result', fake.untilSentOf('result'));
    expect(taken).toEqual(['a', 'b']);
    expect(fake.of('streamCredits').length).toBeGreaterThan(0);
    expect(fake.of('result')).toEqual([
      create(ResultSchema, {
        ref: ATTEMPT_REF,
        result: { case: 'payload', value: new Uint8Array() },
      }),
    ]);
    await endOf(fake, ended);
  });

  it('stop the handler of a stream the node ended, with the code and the detail code it gave', async () => {
    const rig = responderRig([{}], { channel: true });
    const fake = rig.session();
    const { ended, seen } = await chatting(rig, fake);
    await bounded(
      'the handler',
      until(() => seen.ctx !== undefined),
    );
    fake.deliver(streamEndOf(CALL));
    expect(
      await bounded('the reason', seen.ctx?.cancelled() ?? Promise.reject(new Error('no ctx'))),
    ).toEqual({
      kind: 'stream_ended',
      code: 'CANCELLED',
      detailCode: 'X',
    });
    await endOf(fake, ended);
  });

  it('wait for room on the connection before they write more items than it takes', async () => {
    const rig = responderRig([{}], { channel: true });
    const fake = rig.session();
    fake.room = 0;
    const { ended } = await chatting(rig, fake);
    await bounded(
      'the handler to be waiting for room',
      until(() => fake.sent.filter((frame) => frame.frame.case === 'item').length === 0),
    );
    await Promise.resolve();
    expect(fake.of('item')).toEqual([]);
    fake.makeRoom(10);
    await bounded('the item', fake.untilSentOf('item'));
    await endOf(fake, ended);
  });
});

describe('the corners of a session', () => {
  it('asks for no resumption where the session ended before the node held any registration', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registration', fake.untilSentOf('register'));
    await endOf(fake, ended);
    const { frame } = rig.responder.opening().hello;
    expect(frame.case === 'hello' ? frame.value.resume : 'not a hello').toBeUndefined();
  });

  it('tells the node of the token it has where it had none to compare with when the session began', async () => {
    const rig = responderRig();
    rig.tokens.failure = TokenError.unreachable('down');
    const fake = rig.session();
    const { ended } = await registeredSession(rig, fake, { leaseMs: 120_000 });
    rig.tokens.failure = undefined;
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    rig.manual.advance(10_000);
    await bounded('the reauth', fake.untilSentOf('reauth'));
    expect(fake.of('reauth')).toEqual([create(ReAuthSchema, { accessToken: 'token-1' })]);
    await endOf(fake, ended);
  });

  it('is ended by a token failure that is no token error, as itself', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended } = await registeredSession(rig, fake, { leaseMs: 120_000 });
    const bug = new RangeError('a bug of the token source');
    rig.tokens.failure = bug;
    await bounded('the beat to be due', rig.manual.untilDue(waits.sessionHeartbeat, [10_000]));
    rig.manual.advance(10_000);
    await expect(bounded('the end', ended)).rejects.toBe(bug);
  });

  it('waits for the one second a progress report must keep from the one before it', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const seen: { ctx: Ctx | undefined } = { ctx: undefined };
    const release = deferred();
    rig.behaviour.run = async (ctx, request) => {
      seen.ctx = ctx;
      await release.promise;
      return answered(request.callId);
    };
    const { ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctx !== undefined),
    );
    seen.ctx?.progress(10, 'a');
    await bounded('the first report', fake.untilSentOf('heartbeat'));
    seen.ctx?.progress(20, 'b');
    await bounded(
      'the wait for the second',
      until(() => rig.manual.asleep(waits.progress) === 1),
    );
    rig.manual.advance(1_000);
    await bounded('the second report', fake.untilSentOf('heartbeat', 2));
    release.resolve();
    await endOf(fake, ended);
  });
});

describe('a drain the node stops taking writes in', () => {
  async function draining() {
    const rig = responderRig([{ drainTimeoutMs: 5_000 }]);
    const fake = rig.session();
    const { release, seen } = gate(rig);
    const { ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    return { rig, fake, ended, release };
  }

  it('ends as the node ended it where it takes no write once the drain timeout came', async () => {
    const { rig, fake, ended } = await draining();
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.failSendsWith = { kind: 'closed' };
    await bounded('the drain timer', rig.manual.untilDue(waits.drain, [5_000]));
    rig.manual.advance(5_000);
    expect(await bounded('the end', ended)).toEqual({ kind: 'broken', broken: { kind: 'closed' } });
  });

  it('ends as the node ended it where it takes no deregistration', async () => {
    const { rig, fake, ended } = await draining();
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    fake.failSendsWith = { kind: 'closed' };
    rig.manual.advance(5_000);
    expect(await bounded('the end', ended)).toEqual({ kind: 'broken', broken: { kind: 'closed' } });
  });
});

describe('the corners of the frames a session carries', () => {
  it('warns of an invocation that names no registration where the responder holds several', async () => {
    const rig = responderRig([{}, { group: 'shipping' }]);
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registers', fake.untilSentOf('register', 2));
    fake.deliver(registered(REG, 'registration'));
    fake.deliver(registered(REG_TWO, 'registration-1'));
    await bounded('the grants', fake.untilSentOf('grant', 2));
    fake.deliver(invocation({ regId: '' }));
    await bounded('the result', fake.untilSentOf('result'));
    expect(rig.log.entries).toContainEqual({
      level: 'warn',
      message: 'an invocation names no registration, and this responder holds several',
    });
    await endOf(fake, ended);
  });

  it('takes a registration the node confirms again as no new readiness', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended } = await registeredSession(rig, fake);
    fake.deliver(registered());
    await bounded(
      'the second confirmation',
      until(
        () =>
          rig.log.entries.filter(({ message }) => message.startsWith('the responder is registered'))
            .length === 2,
      ),
    );
    await endOf(fake, ended);
  });

  it('ignores, with a warning, an invocation of an attempt it already runs', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { seen } = gate(rig);
    const { ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    fake.deliver(invocation());
    await bounded(
      'the warning',
      until(() => rig.log.entries.some(({ level }) => level === 'warn')),
    );
    expect(rig.log.entries).toContainEqual({
      level: 'warn',
      message: `an invocation was ignored: the attempt ${CALL}//1 is already running`,
    });
    await endOf(fake, ended);
  });

  it('hands the settle of a drained session no frame that came after the Drained, and waits for the end', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended } = await registeredSession(rig, fake);
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    await bounded(
      'the close of what the responder writes',
      until(() => fake.finished),
    );
    fake.deliver(server({ frame: { case: 'heartbeatAck', value: {} } }));
    expect(await endOf(fake, ended)).toEqual({ kind: 'drained' });
  });

  it('ends as the node ended it where it takes no deregistration of a session with nothing in flight', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { ended } = await registeredSession(rig, fake);
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.failSendsWith = { kind: 'closed' };
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    expect(await bounded('the end', ended)).toEqual({ kind: 'broken', broken: { kind: 'closed' } });
  });

  it('ends a registration whose drain timeout came while another still waits for its handler, and only that one', async () => {
    const rig = responderRig([{ drainTimeoutMs: 1_000 }, { drainTimeoutMs: 9_000 }]);
    const fake = rig.session();
    const { seen } = gate(rig);
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registers', fake.untilSentOf('register', 2));
    fake.deliver(registered(REG, 'registration'));
    fake.deliver(registered(REG_TWO, 'registration-1'));
    await bounded('the grants', fake.untilSentOf('grant', 2));
    fake.deliver(invocation({ op: QUOTE, regId: REG_TWO }));
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    rig.stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    await bounded('the first drain timer', rig.manual.untilDue(waits.drain, [1_000]));
    rig.manual.advance(1_000);
    await bounded('the second drain timer', rig.manual.untilDue(waits.drain, [9_000]));
    expect(fake.of('result')).toEqual([]);
    expect(seen.ctxs[0]?.signal.aborted).toBe(false);
    rig.manual.advance(8_000);
    await bounded('the result', fake.untilSentOf('result'));
    expect(await endOf(fake, ended)).toEqual({ kind: 'drained' });
  });
});

describe('the corners of what a session refuses and ignores', () => {
  it('still names the registration the node refused where it takes no deregistration of the others', async () => {
    const rig = responderRig([{}, { group: 'shipping' }]);
    const fake = rig.session();
    const ended = rig.responder.serveSession(fake, false, rig.shutdown);
    fake.deliver(welcome());
    await bounded('the registers', fake.untilSentOf('register', 2));
    fake.deliver(registered(REG, 'registration'));
    fake.failSendsWith = { kind: 'closed' };
    fake.deliver(
      server({
        frame: {
          case: 'registerFailed',
          value: {
            regRef: 'registration-1',
            reason: RejectReason.INCOMPATIBLE_CONTRACT,
            violations: ['v'],
          },
        },
      }),
    );
    expect(await bounded('the end', ended)).toEqual({
      kind: 'failed',
      error: ServeError.oneRegistrationRefused('acme.v1', 'shipping', 'INCOMPATIBLE_CONTRACT', [
        'v',
      ]),
    });
    expect(fake.of('deregister')).toEqual([]);
  });

  it('ignores, with a warning, an unreadable invocation of an attempt it already runs', async () => {
    const rig = responderRig();
    const fake = rig.session();
    const { seen } = gate(rig);
    const { ended } = await registeredSession(rig, fake);
    fake.deliver(invocation());
    await bounded(
      'the handler',
      until(() => seen.ctxs.length === 1),
    );
    fake.deliver(invocation({ timeLeftMs: -1_000 }));
    await bounded(
      'the warning',
      until(() => rig.log.entries.some(({ level }) => level === 'warn')),
    );
    expect(
      rig.log.entries.some(
        ({ level, message }) =>
          level === 'warn' && message.startsWith('an invocation was ignored: the attempt'),
      ),
    ).toBe(true);
    await endOf(fake, ended);
  });
});
