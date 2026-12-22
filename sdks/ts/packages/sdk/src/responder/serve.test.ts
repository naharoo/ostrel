import { create } from '@bufbuild/protobuf';
import { handlers } from '../ops.js';
import { describe, expect, it } from 'vitest';

import { ReconnectBackoff } from '../backoff.js';
import { Bounds } from '../bounds.js';
import { SDK_VERSION } from '../runtime.js';
import { bounded } from '../testing/bounded.js';
import { FakeSession } from '../testing/fake-session.js';
import { FakeTokens } from '../testing/gateway-rig.js';
import { until } from '../testing/until.js';
import { ManualTime } from '../testing/manual-time.js';
import { recordingLog } from '../testing/recording-log.js';
import {
  CANCEL,
  CREATE,
  HASH,
  QUOTE,
  REG,
  answered,
  handlersOf,
  invocation,
  registered,
  server,
  welcome,
  type Behaviour,
} from '../testing/session-rig.js';
import { waits } from '../time.js';
import { TokenError } from '../token.js';
import {
  HelloSchema,
  ResumeSchema,
  type SessionClientFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { RpcFailed } from '../wire/gateway.js';
import { HandlersError } from './handlers.js';
import { RegistrationError } from './registration.js';
import { ServeError } from './serve-error.js';
import { RENEWED_TOKEN_HELD_MS, Serve, sessionOpenBoundMs, type OpenedSession } from './serve.js';

interface Opening {
  readonly hello: SessionClientFrame;
  readonly boundMs: number;
  readonly signal: AbortSignal;
}

type Script = (opening: Opening) => Promise<OpenedSession>;

/** The next session of a script a test wrote, which a responder that opens more than the test expects fails loudly on. */
function scripted(sessions: FakeSession[]): Promise<FakeSession> {
  const next = sessions.shift();
  return next === undefined
    ? Promise.reject(new Error('the responder opened more sessions than the test scripted'))
    : Promise.resolve(next);
}

function rigDeps() {
  return {
    time: new ManualTime().time(),
    bounds: Bounds.DEFAULT,
    backoff: new ReconnectBackoff((window) => window),
    tokens: new FakeTokens(),
    log: recordingLog(),
  };
}

function rig(script: Script) {
  const manual = new ManualTime();
  const tokens = new FakeTokens();
  const log = recordingLog();
  const openings: Opening[] = [];
  const behaviour: Behaviour = {
    run: (_ctx, request) => Promise.resolve(answered(request.callId)),
  };
  const deps = {
    time: manual.time(),
    bounds: Bounds.DEFAULT,
    backoff: new ReconnectBackoff((window) => window),
    tokens,
    log,
    open: (hello: SessionClientFrame, boundMs: number, signal: AbortSignal) => {
      const opening = { hello, boundMs, signal };
      openings.push(opening);
      return script(opening);
    },
  };
  const serve = () =>
    new Serve(deps, handlersOf(behaviour, CREATE, CANCEL)).group('billing').capacity(2);
  return { manual, tokens, log, openings, serve, behaviour };
}

/** A session the node has welcomed and registered everything of. */
async function sessionOf(fake: FakeSession): Promise<FakeSession> {
  fake.deliver(welcome());
  await bounded('the register', fake.untilSentOf('register'));
  fake.deliver(registered());
  await bounded('the grant', fake.untilSentOf('grant'));
  return fake;
}

const refused = (code: 'UNAUTHENTICATED' | 'PERMISSION_DENIED' | 'UNAVAILABLE'): RpcFailed =>
  RpcFailed.refused(code, 'no', false);

async function settled(run: Promise<void>): Promise<unknown> {
  return bounded(
    'the responder to end',
    run.then(
      () => 'ended',
      (error: unknown) => error,
    ),
  );
}

describe('the builder of a responder', () => {
  it('opens the session with a Hello and ends when the node refuses it for good', async () => {
    const { serve, openings } = rig(() => Promise.reject(refused('PERMISSION_DENIED')));
    const ended = await settled(serve().run());
    expect(ended).toEqual(ServeError.refused('PERMISSION_DENIED', 'no'));
    expect(openings).toHaveLength(1);
    expect(openings[0]?.hello.frame.case).toBe('hello');
    expect(openings[0]?.boundMs).toBe(Bounds.DEFAULT.sessionOpenStartMs);
  });

  it('refuses at once what its settings make no registration of, and tells the program waiting for it', async () => {
    const { serve, openings } = rig(() => Promise.reject(refused('UNAVAILABLE')));
    const responder = serve().capacity(0);
    const ready = responder.ready();
    const ended = await settled(responder.run());
    expect(ended).toEqual(
      new RegistrationError(
        'registration 1 (group `billing`): the capacity is no capacity: a capacity of zero serves no invocation',
      ),
    );
    await expect(ready.wait()).rejects.toBe(ended);
    expect(openings).toEqual([]);
  });

  it('refuses handlers that serve nothing, as the handlers error says', async () => {
    const opened = { count: 0 };
    const empty = new Serve(
      {
        ...rigDeps(),
        open: () => {
          opened.count += 1;
          return Promise.reject(refused('UNAVAILABLE'));
        },
      },
      handlers(HASH, Uint8Array.from([1]), []),
    );
    expect(await settled(empty.group('billing').capacity(1).run())).toEqual(
      new HandlersError('no handler is given to serve'),
    );
    expect(opened.count).toBe(0);
  });

  it('narrows what it serves, and puts the labels of the responder under those of a registration that names its own', async () => {
    const fake = new FakeSession();
    const { serve } = rig(() => Promise.resolve(fake));
    const stop = new AbortController();
    const running = serve()
      .only([CREATE])
      .drainTimeoutMs(1_000)
      .responderLabel('zone', 'a')
      .responderLabel('rack', '1')
      .label('zone', 'b')
      .runUntil(stop.signal);
    fake.deliver(welcome());
    await bounded('the register', fake.untilSentOf('register'));
    const [register] = fake.of('register');
    expect(register?.ops).toEqual([CREATE]);
    expect(register?.labels).toEqual({ rack: '1', zone: 'b' });
    stop.abort();
    fake.end({ kind: 'closed' });
    await settled(running);
  });

  it('is ready once the node holds every registration, and the readiness is not undone by a session lost later', async () => {
    const fake = new FakeSession();
    const { serve } = rig(() => Promise.resolve(fake));
    const responder = serve();
    const ready = responder.ready();
    const stop = new AbortController();
    const running = responder.runUntil(stop.signal);
    await sessionOf(fake);
    await bounded('the readiness', ready.wait());
    stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.end({ kind: 'closed' });
    await settled(running);
    await expect(ready.wait()).resolves.toBeUndefined();
  });

  it('fails the signal it had before, as one that never ran, where another is asked for', async () => {
    const { serve } = rig(() => Promise.reject(refused('UNAVAILABLE')));
    const responder = serve();
    const first = responder.ready();
    responder.ready();
    await expect(first.wait()).rejects.toEqual(ServeError.stoppedBeforeReady());
  });

  it('tells the program waiting for it that it stopped without being registered, where it was shut down first', async () => {
    const { serve } = rig(() => new Promise<OpenedSession>(() => undefined));
    const responder = serve();
    const ready = responder.ready();
    const stop = new AbortController();
    stop.abort();
    expect(await settled(responder.runUntil(stop.signal))).toBe('ended');
    await expect(ready.wait()).rejects.toEqual(ServeError.stoppedBeforeReady());
  });

  it('serves the handlers of a second contract in a registration of its own, over the one session', async () => {
    const fake = new FakeSession();
    const { serve, behaviour } = rig(() => Promise.resolve(fake));
    const stop = new AbortController();
    const running = serve()
      .andServe(handlersOf(behaviour, QUOTE))
      .group('shipping')
      .capacity(1)
      .runUntil(stop.signal);
    fake.deliver(welcome());
    await bounded('the registers', fake.untilSentOf('register', 2));
    expect(fake.of('register').map((register) => register.group)).toEqual(['billing', 'shipping']);
    fake.deliver(registered());
    fake.deliver(registered('r_01890a5d-ac96-774b-bcce-b302099a805a', 'registration-1'));
    await bounded('the grants', fake.untilSentOf('grant', 2));
    stop.abort();
    fake.end({ kind: 'closed' });
    await settled(running);
  });
});

describe('the opening of the session', () => {
  it('is bounded at two seconds first, and doubles with each attempt no node answered, up to the cap', () => {
    const bounds = Bounds.DEFAULT;
    expect(
      [0, 1, 2, 3, 4, 5, 40].map((unanswered) => sessionOpenBoundMs(unanswered, bounds)),
    ).toEqual([2_000, 4_000, 8_000, 10_000, 10_000, 10_000, 10_000]);
  });

  it('is tried again after the backoff where a node answered it with a status worth another attempt', async () => {
    const fake = new FakeSession();
    let attempts = 0;
    const { serve, manual, openings, log } = rig(() => {
      attempts += 1;
      return attempts === 1 ? Promise.reject(refused('UNAVAILABLE')) : Promise.resolve(fake);
    });
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    manual.advance(100);
    await until('the second opening', () => openings.length === 2);
    expect(openings).toHaveLength(2);
    expect(log.entries).toContainEqual({
      level: 'info',
      message: 'the node refused the session UNAVAILABLE: no',
    });
    stop.abort();
    fake.end({ kind: 'closed' });
    await settled(running);
  });

  it('is tried again on a new connection, with twice the bound, where no node answered', async () => {
    const fake = new FakeSession();
    let attempts = 0;
    const { serve, manual, openings, log } = rig(() => {
      attempts += 1;
      return attempts === 1 ? Promise.reject(RpcFailed.noNodeAnswered()) : Promise.resolve(fake);
    });
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    manual.advance(100);
    fake.deliver(welcome());
    await bounded('the register', fake.untilSentOf('register'));
    expect(openings.map((opening) => opening.boundMs)).toEqual([2_000, 4_000]);
    expect(log.entries).toContainEqual({
      level: 'info',
      message: 'no node answered the session; the responder opens it again on a new connection',
    });
    stop.abort();
    fake.end({ kind: 'closed' });
    await settled(running);
  });

  it('ends the responder where the client has no token that asking again would give', async () => {
    const cause = new TokenError('refused', 'no');
    const { serve } = rig(() => Promise.reject(RpcFailed.noToken(cause)));
    expect(await settled(serve().run())).toEqual(ServeError.noToken(cause));
  });

  it('is tried again where the token endpoint could not be reached', async () => {
    const fake = new FakeSession();
    let attempts = 0;
    const { serve, manual, log } = rig(() => {
      attempts += 1;
      return attempts === 1
        ? Promise.reject(RpcFailed.noToken(TokenError.unreachable('down')))
        : Promise.resolve(fake);
    });
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    expect(log.entries).toContainEqual({
      level: 'info',
      message: 'the responder has no access token yet: the token endpoint cannot be reached: down',
    });
    manual.advance(100);
    fake.end({ kind: 'closed' });
    stop.abort();
    await settled(running);
  });

  it('is tried again where the rpc never reached a node', async () => {
    const { serve, manual, log } = rig(() => Promise.reject(RpcFailed.unwritten('refused')));
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    expect(log.entries).toContainEqual({
      level: 'info',
      message: 'no node received the opening of the session: refused',
    });
    stop.abort();
    manual.advance(100);
    await settled(running);
  });

  it('ends the responder as refused where the node broke the protocol while opening it', async () => {
    const { ProtocolViolation } = await import('../outcome.js');
    const { serve } = rig(() => Promise.reject(RpcFailed.violated(ProtocolViolation.emptyFrame())));
    expect(await settled(serve().run())).toEqual(
      ServeError.refused('INTERNAL', "a server frame of the call's stream carries no frame"),
    );
  });

  it('is given up where the shutdown comes while it is made, and a session that opens late is cancelled', async () => {
    const fake = new FakeSession();
    let finish: ((session: OpenedSession) => void) | undefined;
    const { serve, openings } = rig(
      () =>
        new Promise<OpenedSession>((resolve) => {
          finish = resolve;
        }),
    );
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await until('the opening', () => openings.length === 1);
    stop.abort();
    await settled(running);
    expect(openings[0]?.signal.aborted).toBe(true);
    finish?.(fake);
    await until('the cancel', () => fake.cancelled);
  });
});

describe('where a responder writes what it has to say', () => {
  it('writes every level to the log the program named, and nothing to the one it would have used', async () => {
    const named = recordingLog();
    const first = new FakeSession();
    const second = new FakeSession();
    const { serve, manual, log } = rig(() => scripted([first, second]));
    const stop = new AbortController();
    const running = serve().logTo(named).runUntil(stop.signal);
    await sessionOf(first);

    first.end({ kind: 'rpc', code: 'UNAVAILABLE', message: 'restarting' });
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));

    expect(named.entries).toContainEqual({
      level: 'info',
      message: 'the responder reconnects: the node ended the session UNAVAILABLE: restarting',
    });
    expect(log.entries).toEqual([]);
    stop.abort();
    await running.catch(() => undefined);
  });
});

describe('a responder that lost its session', () => {
  it('opens the next one after the backoff, which starts again once the registration was held', async () => {
    const first = new FakeSession();
    const second = new FakeSession();
    const sessions = [first, second];
    const { serve, manual, openings } = rig(() => scripted(sessions));
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await sessionOf(first);
    first.end({ kind: 'rpc', code: 'UNAVAILABLE', message: 'restarting' });
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    manual.advance(100);
    second.deliver(welcome({ sessionId: 's_2' }));
    second.deliver(registered());
    await bounded('the second grant', second.untilSentOf('grant'));
    expect(second.of('register')).toEqual([]);
    expect(openings).toHaveLength(2);
    expect(openings[1]?.hello.frame).toEqual({
      case: 'hello',
      value: create(HelloSchema, {
        sdk: 'ostrel-ts',
        sdkVersion: SDK_VERSION,
        protocol: 'ostrel.gateway.v1',
        capabilities: ['drain_ack', 'progress', 'resume', 'streams'],
        resume: create(ResumeSchema, {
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
        }),
      }),
    });
    stop.abort();
    second.end({ kind: 'closed' });
    await settled(running);
  });

  it('ends where the node ends the session with a status no other attempt would change', async () => {
    const first = new FakeSession();
    const { serve } = rig(() => Promise.resolve(first));
    const running = serve().run();
    await sessionOf(first);
    first.end({ kind: 'rpc', code: 'PERMISSION_DENIED', message: 'revoked' });
    expect(await settled(running)).toEqual(ServeError.refused('PERMISSION_DENIED', 'revoked'));
  });

  it('renews the token once where the node ended the session unauthenticated, and ends where it does again within a minute', async () => {
    const first = new FakeSession();
    const second = new FakeSession();
    const sessions = [first, second];
    const { serve, manual, tokens } = rig(() => scripted(sessions));
    const running = serve().run();
    first.end({ kind: 'rpc', code: 'UNAUTHENTICATED', message: 'expired' });
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    expect(tokens.renewals).toBe(1);
    manual.advance(100);
    second.end({ kind: 'rpc', code: 'UNAUTHENTICATED', message: 'still' });
    expect(await settled(running)).toEqual(ServeError.refused('UNAUTHENTICATED', 'still'));
    expect(tokens.renewals).toBe(1);
  });

  it('is given the renewal again where the renewed token was accepted for a minute', async () => {
    const first = new FakeSession();
    const second = new FakeSession();
    const sessions = [first, second];
    const { serve, manual, tokens, openings } = rig(() => scripted(sessions));
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    first.end({ kind: 'rpc', code: 'UNAUTHENTICATED', message: 'expired' });
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    expect(tokens.renewals).toBe(1);
    manual.advance(100);
    await until('the second opening', () => openings.length === 2);
    second.deliver(welcome({ sessionId: 's_2', leaseMs: 120_000 }));
    await bounded('the register', second.untilSentOf('register'));
    second.deliver(registered());
    await bounded('the grant', second.untilSentOf('grant'));
    manual.advance(RENEWED_TOKEN_HELD_MS);
    second.end({ kind: 'rpc', code: 'UNAUTHENTICATED', message: 'expired again' });
    await bounded(
      'the backoff after the second session, which held the registration and so begins its failures again',
      manual.untilDue(waits.reconnectBackoff, [100 + RENEWED_TOKEN_HELD_MS + 100]),
    );
    expect(tokens.renewals).toBe(2);
    stop.abort();
    expect(await settled(running)).toBe('ended');
  });

  it('waits the time the node names before it continues elsewhere, and its backoff starts again', async () => {
    const first = new FakeSession();
    const second = new FakeSession();
    const sessions = [first, second];
    const { serve, manual, openings } = rig(() => scripted(sessions));
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await sessionOf(first);
    first.deliver(
      server({ frame: { case: 'goAway', value: { reconnectAfter: { seconds: 2n, nanos: 0 } } } }),
    );
    await bounded('the pause', manual.untilDue(waits.reconnectBackoff, [2_000]));
    expect(openings).toHaveLength(1);
    manual.advance(2_000);
    second.deliver(welcome({ sessionId: 's_2' }));
    second.deliver(registered());
    await bounded('the second grant', second.untilSentOf('grant'));
    expect(second.of('register')).toEqual([]);
    stop.abort();
    second.end({ kind: 'closed' });
    await settled(running);
  });

  it('serves the handlers of the attempts it still holds across a session lost', async () => {
    const first = new FakeSession();
    const second = new FakeSession();
    const sessions = [first, second];
    const { serve, manual } = rig(() => scripted(sessions));
    const running = serve().run();
    await sessionOf(first);
    first.deliver(invocation());
    await bounded('the result', first.untilSentOf('result'));
    first.end({ kind: 'closed' });
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    manual.advance(100);
    second.deliver(welcome({ sessionId: 's_2' }));
    second.deliver(registered());
    await bounded('the result again', second.untilSentOf('result'));
    expect(second.of('result')[0]).toEqual(first.of('result')[0]);
    second.end({ kind: 'rpc', code: 'PERMISSION_DENIED', message: 'done' });
    expect(await settled(running)).toEqual(ServeError.refused('PERMISSION_DENIED', 'done'));
  });
});

describe('the shutdown of a responder', () => {
  it('ends in order, the node told, where the session drained', async () => {
    const fake = new FakeSession();
    const { serve } = rig(() => Promise.resolve(fake));
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await sessionOf(fake);
    stop.abort();
    await bounded('the drain', fake.untilSentOf('drain'));
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    await bounded('the deregister', fake.untilSentOf('deregister'));
    fake.end({ kind: 'closed' });
    expect(await settled(running)).toBe('ended');
    expect(fake.cancelled).toBe(true);
  });

  it('does not wait to reconnect where it shut down with nothing left to wait for', async () => {
    const fake = new FakeSession();
    const { serve, openings } = rig(() => Promise.resolve(fake));
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await sessionOf(fake);
    stop.abort();
    fake.end({ kind: 'rpc', code: 'UNAVAILABLE', message: 'gone' });
    expect(await settled(running)).toBe('ended');
    expect(openings).toHaveLength(1);
  });

  it('does not wait to continue elsewhere where it shut down with nothing left to wait for', async () => {
    const fake = new FakeSession();
    const { serve, openings } = rig(() => Promise.resolve(fake));
    const stop = new AbortController();
    const running = serve().runUntil(stop.signal);
    await sessionOf(fake);
    stop.abort();
    fake.deliver(server({ frame: { case: 'goAway', value: {} } }));
    expect(await settled(running)).toBe('ended');
    expect(openings).toHaveLength(1);
  });

  it('stops reconnecting when the drain timeout passes with a handler that never returns', async () => {
    const first = new FakeSession();
    const { serve, manual, behaviour } = rig(() => Promise.resolve(first));
    const behaviourRuns = { count: 0 };
    behaviour.run = () => {
      behaviourRuns.count += 1;
      return new Promise(() => undefined);
    };
    const stop = new AbortController();
    const running = serve().drainTimeoutMs(5_000).runUntil(stop.signal);
    await sessionOf(first);
    first.deliver(invocation());
    await until('the handler', () => behaviourRuns.count === 1);
    first.end({ kind: 'closed' });
    stop.abort();
    await bounded('the pause', manual.untilDue(waits.reconnectBackoff, [100]));
    manual.advance(5_000);
    expect(await settled(running)).toBe('ended');
  });
});

describe('a responder that was told to stop while its session was lost', () => {
  /** A responder whose first session was lost with a handler that never returns, and whose second opens as the test says. */
  async function reconnecting() {
    const first = new FakeSession();
    const later: {
      resolve: (session: OpenedSession) => void;
      reject: (error: unknown) => void;
    } = {
      resolve: () => undefined,
      reject: () => undefined,
    };
    const calls = { count: 0 };
    const { serve, manual, behaviour, openings } = rig(() => {
      calls.count += 1;
      return calls.count === 1
        ? Promise.resolve(first)
        : new Promise<OpenedSession>((resolve, reject) => {
            later.resolve = resolve;
            later.reject = reject;
          });
    });
    const started = { count: 0 };
    behaviour.run = () => {
      started.count += 1;
      return new Promise(() => undefined);
    };
    const stop = new AbortController();
    const running = serve().drainTimeoutMs(5_000).runUntil(stop.signal);
    await sessionOf(first);
    first.deliver(invocation());
    await until('the handler', () => started.count === 1);
    stop.abort();
    await bounded('the drain', first.untilSentOf('drain'));
    first.end({ kind: 'closed' });
    await bounded('the backoff', manual.untilDue(waits.reconnectBackoff, [100]));
    manual.advance(100);
    await until('the second opening', () => openings.length === 2);
    return { running, manual, later };
  }

  it('gives up opening a session when the drain timeout passes, and cancels one that opens after', async () => {
    const { running, manual, later } = await reconnecting();
    await bounded('the wait for the deadline', manual.untilAsleep(waits.reconnectDeadline, 1));
    manual.advance(4_900);
    expect(await settled(running)).toBe('ended');
    const late = new FakeSession();
    later.resolve(late);
    await until('the cancel', () => late.cancelled);
  });

  it('lets a failure of the opening it gave up be', async () => {
    const { running, manual, later } = await reconnecting();
    await bounded('the wait for the deadline', manual.untilAsleep(waits.reconnectDeadline, 1));
    manual.advance(4_900);
    expect(await settled(running)).toBe('ended');
    later.reject(refused('UNAVAILABLE'));
    await Promise.resolve();
  });

  it('serves the session that opens before the drain timeout passes', async () => {
    const { running, later } = await reconnecting();
    const second = new FakeSession();
    later.resolve(second);
    second.deliver(welcome({ sessionId: 's_2' }));
    second.deliver(registered());
    second.end({ kind: 'rpc', code: 'PERMISSION_DENIED', message: 'done' });
    expect(await settled(running)).toEqual(ServeError.refused('PERMISSION_DENIED', 'done'));
  });
});

describe('a session the node breaks the protocol of', () => {
  it('ends the responder with the violation, which no other session would change', async () => {
    const fake = new FakeSession();
    const { serve } = rig(() => Promise.resolve(fake));
    const running = serve().run();
    fake.deliver(server({ frame: { case: 'drained', value: {} } }));
    expect(await settled(running)).toEqual(
      ServeError.violated("the session's first frame is a Drained, not a Welcome"),
    );
  });
});
