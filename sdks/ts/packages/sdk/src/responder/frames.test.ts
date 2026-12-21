import { create, type MessageInitShape } from '@bufbuild/protobuf';
import { timestampFromMs } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';

import { SDK_NAME, SDK_VERSION } from '../runtime.js';
import { AccessToken } from '../token.js';
import {
  AttemptRefSchema,
  ExchangePattern,
  HeartbeatSchema,
  InvocationSchema,
  type Invocation,
  OutcomeCode,
  RegisterSchema,
  RejectReason,
  ResumeSchema,
  SdkStatus,
  SessionClientFrameSchema,
  SessionServerFrameSchema,
  WelcomeSchema,
  AttemptState_State,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import {
  RESPONDER_CAPABILITIES,
  SessionViolation,
  deregister,
  drain,
  firstWelcome,
  grant,
  heartbeat,
  hello,
  progressHeartbeat,
  reauth,
  registerFrame,
  resultFrame,
  served,
  streamCredits,
  streamItem,
  wireAttempt,
  type Invoked,
} from './frames.js';

const CALL = 'c_01890a5d-ac96-774b-bcce-b302099a8057';
const REG = 'r_01890a5d-ac96-774b-bcce-b302099a8058';
const ATTEMPT = { callId: CALL, branch: '', attempt: 1 };
const WIRE_ATTEMPT = { callId: CALL, branch: '', attempt: 1 };

function client(init: MessageInitShape<typeof SessionClientFrameSchema>) {
  return create(SessionClientFrameSchema, init);
}

function server(init: MessageInitShape<typeof SessionServerFrameSchema>) {
  return create(SessionServerFrameSchema, init);
}

const welcomeInit = {
  sessionId: 's_1',
  nodeId: 'n_1',
  capabilities: ['progress', 'resume'],
  leaseTtl: { seconds: 30n, nanos: 0 },
  heartbeatInterval: { seconds: 10n, nanos: 500_000_000 },
  sdkStatus: SdkStatus.DEPRECATED,
  gone: [WIRE_ATTEMPT],
} satisfies MessageInitShape<typeof WelcomeSchema>;

type InvocationInit = Exclude<MessageInitShape<typeof InvocationSchema>, Invocation>;

function invocation(changes: InvocationInit = {}) {
  const value: InvocationInit = {
    ref: WIRE_ATTEMPT,
    op: 'acme.v1.Orders/Create',
    exchangePattern: ExchangePattern.REQUEST_RESPONSE,
    deadline: timestampFromMs(1_700_000_005_000),
    payload: Uint8Array.from([9]),
    client: { id: 'client-1', labels: { team: 'a' } },
    regId: REG,
    ...changes,
  };
  return server({ frame: { case: 'invocation', value: create(InvocationSchema, value) } });
}

function invoked(changes: InvocationInit = {}): Invoked {
  const result = served(invocation(changes));
  if (result.kind !== 'invocation') {
    throw new Error(`the frame was read as ${result.kind}`);
  }
  return result.invoked;
}

function unreadable(changes: InvocationInit) {
  const result = served(invocation(changes));
  if (result.kind !== 'unreadable_invocation') {
    throw new Error(`the frame was read as ${result.kind}`);
  }
  return result;
}

describe('the frames a responder writes', () => {
  it('open with a Hello that names this sdk, the protocol and the features it uses', () => {
    expect(RESPONDER_CAPABILITIES).toEqual(['drain_ack', 'progress', 'resume', 'streams']);
    expect(SDK_NAME).toBe('ostrel-ts');
    expect(hello(undefined)).toEqual(
      client({
        frame: {
          case: 'hello',
          value: {
            sdk: SDK_NAME,
            sdkVersion: SDK_VERSION,
            protocol: 'ostrel.gateway.v1',
            capabilities: ['drain_ack', 'progress', 'resume', 'streams'],
          },
        },
      }),
    );
  });

  it('may ask the node to resume the last Session', () => {
    const resume = create(ResumeSchema, { previousSessionId: 's_0' });
    expect(hello(resume).frame).toEqual(
      client({
        frame: {
          case: 'hello',
          value: {
            sdk: SDK_NAME,
            sdkVersion: SDK_VERSION,
            protocol: 'ostrel.gateway.v1',
            capabilities: ['drain_ack', 'progress', 'resume', 'streams'],
            resume,
          },
        },
      }).frame,
    );
  });

  it('are the grant, heartbeat, drain, deregistration and reauthentication the protocol names', () => {
    expect(grant(REG, 3).frame).toEqual(
      client({ frame: { case: 'grant', value: { regId: REG, n: 3 } } }).frame,
    );
    expect(heartbeat([ATTEMPT]).frame).toEqual({
      case: 'heartbeat',
      value: create(HeartbeatSchema, { inFlight: [{ ref: WIRE_ATTEMPT }] }),
    });
    expect(drain().frame.case).toBe('drain');
    expect(deregister(REG).frame).toEqual(
      client({ frame: { case: 'deregister', value: { regId: REG } } }).frame,
    );
    expect(reauth(new AccessToken('t-2')).frame).toEqual(
      client({ frame: { case: 'reauth', value: { accessToken: 't-2' } } }).frame,
    );
  });

  it('carry what an attempt reported in a heartbeat of that attempt alone', () => {
    expect(progressHeartbeat(ATTEMPT, { percent: 40, message: 'half' }).frame).toEqual(
      client({
        frame: {
          case: 'heartbeat',
          value: {
            inFlight: [{ ref: WIRE_ATTEMPT, progress: { percent: 40, message: 'half' } }],
          },
        },
      }).frame,
    );
    expect(progressHeartbeat(ATTEMPT, { percent: undefined, message: 'x' }).frame).toEqual(
      client({
        frame: {
          case: 'heartbeat',
          value: { inFlight: [{ ref: WIRE_ATTEMPT, progress: { message: 'x' } }] },
        },
      }).frame,
    );
    const withoutPercent = progressHeartbeat(ATTEMPT, { percent: undefined, message: 'x' });
    expect(
      withoutPercent.frame.case === 'heartbeat'
        ? withoutPercent.frame.value.inFlight[0]?.progress?.percent
        : 'no heartbeat',
    ).toBeUndefined();
  });

  it('carry the items and credits of a stream by the attempt that owns it', () => {
    expect(streamItem(ATTEMPT, 4, Uint8Array.from([1])).frame).toEqual(
      client({
        frame: {
          case: 'item',
          value: { ref: WIRE_ATTEMPT, seq: 4n, payload: Uint8Array.from([1]) },
        },
      }).frame,
    );
    expect(streamCredits(ATTEMPT, 2, 1024).frame).toEqual(
      client({
        frame: {
          case: 'streamCredits',
          value: { ref: WIRE_ATTEMPT, items: 2, bytes: 1024n },
        },
      }).frame,
    );
  });

  it('write a registration as a Register frame and an attempt as the reference the wire names', () => {
    const register = create(RegisterSchema, { regRef: 'registration' });
    expect(registerFrame(register).frame).toEqual({ case: 'register', value: register });
    expect(wireAttempt({ callId: CALL, branch: 'eu', attempt: 3 })).toEqual(
      create(AttemptRefSchema, { callId: CALL, branch: 'eu', attempt: 3 }),
    );
  });

  it('write the result of an attempt by the reference of the attempt', () => {
    expect(resultFrame(ATTEMPT, { kind: 'cancelled' }).frame).toEqual(
      client({
        frame: {
          case: 'result',
          value: { ref: WIRE_ATTEMPT, result: { case: 'cancelled', value: {} } },
        },
      }).frame,
    );
  });
});

describe('the first frame of a session', () => {
  it('is a Welcome, read as what the node tells of the session it opened', () => {
    const welcomed = firstWelcome(server({ frame: { case: 'welcome', value: welcomeInit } }));
    expect(welcomed.sessionId).toBe('s_1');
    expect(welcomed.leaseTtlMs).toBe(30_000);
    expect(welcomed.heartbeatIntervalMs).toBe(10_500);
    expect(welcomed.sdkStatus).toBe('deprecated');
    expect(welcomed.gone).toEqual([ATTEMPT]);
    expect(welcomed.lists('resume')).toBe(true);
    expect(welcomed.lists('drain_ack')).toBe(false);
  });

  it('reads an sdk status of supported, and any other as unspecified', () => {
    const status = (sdkStatus: SdkStatus) =>
      firstWelcome(server({ frame: { case: 'welcome', value: { ...welcomeInit, sdkStatus } } }))
        .sdkStatus;
    expect(status(SdkStatus.SUPPORTED)).toBe('supported');
    expect(status(SdkStatus.SDK_STATUS_UNSPECIFIED)).toBe('unspecified');
  });

  it.each([
    [{ sessionId: '' }, 'the Welcome names no session id'],
    [{ heartbeatInterval: undefined }, 'the Welcome names no positive heartbeat interval'],
    [
      { heartbeatInterval: { seconds: 0n, nanos: 0 } },
      'the Welcome names no positive heartbeat interval',
    ],
    [
      { heartbeatInterval: { seconds: -1n, nanos: 0 } },
      'the Welcome names no positive heartbeat interval',
    ],
    [{ leaseTtl: undefined }, 'the Welcome names no positive lease ttl'],
    [{ leaseTtl: { seconds: 0n, nanos: 0 } }, 'the Welcome names no positive lease ttl'],
    [
      { gone: [{ callId: 'x', branch: '', attempt: 1 }] },
      'the session names `x//1`, which is no attempt',
    ],
  ] satisfies [MessageInitShape<typeof WelcomeSchema>, string][])(
    'is refused when the Welcome is case %#',
    (changes, why) => {
      expect(() =>
        firstWelcome(server({ frame: { case: 'welcome', value: { ...welcomeInit, ...changes } } })),
      ).toThrow(new SessionViolation(why));
    },
  );

  it.each([
    [server({}), 'a server frame of the session carries no frame'],
    [
      server({ frame: { case: 'drained', value: {} } }),
      "the session's first frame is a Drained, not a Welcome",
    ],
    [
      server({ frame: { case: 'invocation', value: {} } }),
      "the session's first frame is an Invocation, not a Welcome",
    ],
  ])('is refused when it is %#', (frame, why) => {
    expect(() => firstWelcome(frame)).toThrow(new SessionViolation(why));
  });
});

describe('the first frame that is not a Welcome', () => {
  it.each([
    ['registered', 'a Registered'],
    ['registerFailed', 'a RegisterFailed'],
    ['invocation', 'an Invocation'],
    ['heartbeatAck', 'a HeartbeatAck'],
    ['resultAck', 'a ResultAck'],
    ['cancel', 'a CancelInvocation'],
    ['item', 'an item'],
    ['streamCredits', 'stream credits'],
    ['halfClose', 'a half-close'],
    ['streamEnd', 'a stream end'],
    ['reauthOk', 'a ReAuthOk'],
    ['goAway', 'a GoAway'],
    ['drained', 'a Drained'],
  ] as const)('is named a %s in the violation that refuses it', (kind, name) => {
    expect(() => firstWelcome(server({ frame: { case: kind, value: {} } }))).toThrow(
      new SessionViolation(`the session's first frame is ${name}, not a Welcome`),
    );
  });
});

describe('the frames of the node, read', () => {
  it.each([
    [
      { case: 'registered', value: { regRef: 'registration', regId: REG } },
      { kind: 'registered', regRef: 'registration', regId: REG },
    ],
    [
      {
        case: 'registerFailed',
        value: {
          regRef: 'registration',
          reason: RejectReason.INCOMPATIBLE_CONTRACT,
          violations: ['v1'],
        },
      },
      {
        kind: 'register_failed',
        regRef: 'registration',
        reason: 'INCOMPATIBLE_CONTRACT',
        violations: ['v1'],
      },
    ],
    [
      {
        case: 'registerFailed',
        value: { regRef: 'r', reason: RejectReason.REJECT_REASON_UNSPECIFIED },
      },
      { kind: 'register_failed', regRef: 'r', reason: 'REJECT_REASON_UNSPECIFIED', violations: [] },
    ],
    [
      { case: 'resultAck', value: { ref: WIRE_ATTEMPT, accepted: true, retry: false } },
      { kind: 'result_ack', attempt: ATTEMPT, accepted: true, retry: false },
    ],
    [
      { case: 'cancel', value: { ref: WIRE_ATTEMPT, reason: 'caller gave up' } },
      { kind: 'cancel', attempt: ATTEMPT, reason: 'caller gave up' },
    ],
    [{ case: 'reauthOk', value: {} }, { kind: 'reauthed' }],
    [{ case: 'drained', value: {} }, { kind: 'drained' }],
    [
      { case: 'goAway', value: { reconnectAfter: { seconds: 2n, nanos: 0 } } },
      { kind: 'go_away', reconnectAfterMs: 2_000 },
    ],
    [
      { case: 'goAway', value: {} },
      { kind: 'go_away', reconnectAfterMs: undefined },
    ],
    [
      { case: 'goAway', value: { reconnectAfter: { seconds: -1n, nanos: 0 } } },
      { kind: 'go_away', reconnectAfterMs: undefined },
    ],
    [
      { case: 'item', value: { ref: WIRE_ATTEMPT, seq: 7n, payload: Uint8Array.from([5]) } },
      { kind: 'stream_item', attempt: ATTEMPT, seq: 7, payload: Uint8Array.from([5]) },
    ],
    [
      { case: 'streamCredits', value: { ref: WIRE_ATTEMPT, items: 3, bytes: 99n } },
      { kind: 'stream_credits', attempt: ATTEMPT, items: 3, bytes: 99 },
    ],
    [
      { case: 'halfClose', value: { ref: WIRE_ATTEMPT, seq: 4n } },
      { kind: 'stream_half_close', attempt: ATTEMPT, seq: 4 },
    ],
    [
      {
        case: 'streamEnd',
        value: {
          ref: WIRE_ATTEMPT,
          outcome: { code: OutcomeCode.DEADLINE_EXCEEDED, detailCode: 'IDLE' },
        },
      },
      { kind: 'stream_end', attempt: ATTEMPT, code: 'DEADLINE_EXCEEDED', detailCode: 'IDLE' },
    ],
    [
      { case: 'streamEnd', value: { ref: WIRE_ATTEMPT } },
      { kind: 'stream_end', attempt: ATTEMPT, code: 'STREAM_INTERRUPTED', detailCode: '' },
    ],
    [
      {
        case: 'streamEnd',
        value: {
          ref: WIRE_ATTEMPT,
          outcome: { code: OutcomeCode.OUTCOME_CODE_UNSPECIFIED, detailCode: 'X' },
        },
      },
      { kind: 'stream_end', attempt: ATTEMPT, code: 'STREAM_INTERRUPTED', detailCode: 'X' },
    ],
  ] satisfies [MessageInitShape<typeof SessionServerFrameSchema>['frame'], object][])(
    'reads %# as what it says',
    (frame, expected) => {
      expect(served(server({ frame }))).toEqual(expected);
    },
  );

  it('reads a second Welcome as a Welcome, which the session refuses where it is read', () => {
    expect(served(server({ frame: { case: 'welcome', value: welcomeInit } })).kind).toBe('welcome');
  });

  it('reads a heartbeat ack as the registrations the node holds and the state of each attempt', () => {
    const result = served(
      server({
        frame: {
          case: 'heartbeatAck',
          value: {
            registrations: [{ regId: REG, live: false }],
            attempts: [
              { ref: WIRE_ATTEMPT, state: AttemptState_State.RUNNING },
              {
                ref: { ...WIRE_ATTEMPT, attempt: 2 },
                state: AttemptState_State.CANCEL_REQUESTED,
                cancelReason: 'why',
              },
              { ref: { ...WIRE_ATTEMPT, attempt: 3 }, state: AttemptState_State.GONE },
            ],
          },
        },
      }),
    );
    expect(result).toEqual({
      kind: 'heartbeat_ack',
      registrations: [{ regId: REG, live: false }],
      attempts: [
        { attempt: ATTEMPT, status: { kind: 'running' } },
        {
          attempt: { ...ATTEMPT, attempt: 2 },
          status: { kind: 'cancel_requested', reason: 'why' },
        },
        { attempt: { ...ATTEMPT, attempt: 3 }, status: { kind: 'gone' } },
      ],
    });
  });

  it.each([
    [
      { case: 'registered', value: { regRef: 'r', regId: 'nonsense' } },
      'the session names `nonsense`, which is no registration',
    ],
    [{ case: 'resultAck', value: { accepted: true } }, 'a frame of the session names no attempt'],
    [
      { case: 'cancel', value: { ref: { callId: 'x', branch: '', attempt: 1 } } },
      'the session names `x//1`, which is no attempt',
    ],
    [
      { case: 'item', value: { ref: { callId: CALL, branch: 'Bad', attempt: 1 } } },
      `the session names \`${CALL}/Bad/1\`, which is no attempt`,
    ],
    [
      { case: 'halfClose', value: { ref: { callId: CALL, branch: '', attempt: 0 } } },
      `the session names \`${CALL}//0\`, which is no attempt`,
    ],
    [
      { case: 'heartbeatAck', value: { registrations: [{ regId: 'x', live: true }] } },
      'the session names `x`, which is no registration',
    ],
    [
      { case: 'heartbeatAck', value: { attempts: [{ ref: WIRE_ATTEMPT }] } },
      'a HeartbeatAck reports an attempt in a state this sdk cannot read',
    ],
  ] satisfies [MessageInitShape<typeof SessionServerFrameSchema>['frame'], string][])(
    'refuses %# as a node that breaks the protocol',
    (frame, why) => {
      expect(() => served(server({ frame }))).toThrow(new SessionViolation(why));
    },
  );

  it('refuses a frame that carries no frame', () => {
    expect(() => served(server({}))).toThrow(
      new SessionViolation('a server frame of the session carries no frame'),
    );
  });

  it('names a second Welcome as a node that welcomed the session twice', () => {
    expect(SessionViolation.welcomeTwice().message).toBe('the node welcomed the session twice');
  });

  it('names a Drained nobody asked for as an unexpected frame', () => {
    expect(SessionViolation.drainedUnasked().message).toBe(
      'the session carried a Drained, which a responder of unary ops never receives',
    );
  });
});

describe('an invocation, read', () => {
  it('is the op, the request, the registration that claimed it and what the node said of the call', () => {
    const read = invoked({
      idempotencyKey: 'k',
      tenant: 'acme',
      metadata: { 'x-a': 'b' },
      declaredErrors: ['acme.v1.Gone'],
      requestType: 'acme.v1.Request',
      responseType: 'acme.v1.Response',
      attemptDeadline: timestampFromMs(1_700_000_003_000),
      timeLeft: { seconds: 2n, nanos: 500_000_000 },
      forwardedToken: 'jwt',
      user: { id: 'u-1', attributes: { age: { kind: { case: 'intValue', value: 12n } } } },
      trace: { traceparent: 'tp', tracestate: 'ts', baggage: 'bg' },
    });
    expect(read.regId).toBe(REG);
    expect(read.op).toBe('acme.v1.Orders/Create');
    expect(read.payload).toEqual(Uint8Array.from([9]));
    expect(read.timeLeftMs).toBe(2_500);
    expect(read.stream).toBeUndefined();
    expect(read.details.attempt).toEqual(ATTEMPT);
    expect(read.details.deadlineMs).toBe(1_700_000_003_000);
    expect(read.details.attemptDeadlineMs).toBe(1_700_000_003_000);
    expect(read.details.idempotencyKey).toBe('k');
    expect(read.details.tenant).toBe('acme');
    expect(read.details.metadata).toEqual(new Map([['x-a', 'b']]));
    expect(read.details.declaredErrors).toEqual(['acme.v1.Gone']);
    expect(read.details.requestType).toBe('acme.v1.Request');
    expect(read.details.responseType).toBe('acme.v1.Response');
    expect(read.details.client.id).toBe('client-1');
    expect(read.details.client.labels).toEqual(new Map([['team', 'a']]));
    expect(read.details.client.attributes).toBeUndefined();
    expect(read.details.user?.id).toBe('u-1');
    expect(read.details.user?.attributes?.get('age')?.asInt()).toBe(12n);
    expect(read.details.forwardedToken?.expose()).toBe('jwt');
    expect(read.details.trace).toEqual({ traceparent: 'tp', tracestate: 'ts', baggage: 'bg' });
  });

  it('keeps the call deadline where the attempt deadline is later, and the earlier of the two otherwise', () => {
    expect(
      invoked({ attemptDeadline: timestampFromMs(1_700_000_009_000) }).details.deadlineMs,
    ).toBe(1_700_000_005_000);
    expect(
      invoked({ attemptDeadline: timestampFromMs(1_700_000_002_000) }).details.deadlineMs,
    ).toBe(1_700_000_002_000);
  });

  it('has no key, user, forwarded token, time left or trace where the node named none', () => {
    const read = invoked({ idempotencyKey: '', user: { id: '' }, forwardedToken: '' });
    expect(read.details.idempotencyKey).toBeUndefined();
    expect(read.details.user).toBeUndefined();
    expect(read.details.forwardedToken).toBeUndefined();
    expect(read.details.trace).toBeUndefined();
    expect(read.timeLeftMs).toBeUndefined();
    expect(read.details.attemptDeadlineMs).toBeUndefined();
  });

  it('reads the attributes of every kind a user carries, one of no kind left out', () => {
    const read = invoked({
      user: {
        id: 'u',
        attributes: {
          s: { kind: { case: 'stringValue', value: 'x' } },
          b: { kind: { case: 'boolValue', value: true } },
          l: { kind: { case: 'stringListValue', value: { values: ['a'] } } },
          none: {},
        },
      },
    });
    const attributes = read.details.user?.attributes;
    expect(attributes?.size).toBe(3);
    expect(attributes?.get('s')?.asString()).toBe('x');
    expect(attributes?.get('b')?.asBool()).toBe(true);
    expect(attributes?.get('l')?.asStringList()).toEqual(['a']);
    expect(attributes?.get('none')).toBeUndefined();
  });

  it('reads the exchange pattern of a stream, and the limits it names or none', () => {
    const watch = invoked({
      exchangePattern: ExchangePattern.REQUEST_STREAM,
      initialCredits: 4,
      initialCreditBytes: 2048n,
      stream: { windowItems: 4, maxItemBytes: 100n, maxItems: 9n },
    });
    expect(watch.stream).toEqual({
      kind: 'requestStream',
      firstItemCarried: false,
      credits: 4,
      creditBytes: 2048,
      maxItemBytes: 100,
      maxItems: 9,
    });
    const chat = invoked({ exchangePattern: ExchangePattern.CHANNEL, payload: undefined });
    expect(chat.stream).toEqual({
      kind: 'channel',
      firstItemCarried: false,
      credits: 0,
      creditBytes: 0,
      maxItemBytes: Number.POSITIVE_INFINITY,
      maxItems: undefined,
    });
    const sync = invoked({
      exchangePattern: ExchangePattern.STREAM_REQUEST,
      stream: { maxItems: 0n },
    });
    expect(sync.stream).toEqual({
      kind: 'streamRequest',
      firstItemCarried: true,
      credits: 0,
      creditBytes: 0,
      maxItemBytes: 0,
      maxItems: undefined,
    });
  });

  it.each([
    [{ ref: undefined }, undefined, 'the invocation names no attempt'],
    [
      { ref: { callId: 'x', branch: '', attempt: 1 } },
      undefined,
      'the invocation names `x//1`, which is no attempt',
    ],
    [{ op: 'Orders' }, ATTEMPT, 'the invocation names `Orders`, which is no op id'],
    [
      { regId: 'nonsense' },
      ATTEMPT,
      'the invocation names `nonsense`, which is no registration id',
    ],
    [{ regId: '' }, ATTEMPT, 'the invocation names ``, which is no registration id'],
    [{ deadline: undefined }, ATTEMPT, 'the invocation carries no deadline'],
    [
      { deadline: { seconds: 99_999_999_999_999n, nanos: 0 } },
      ATTEMPT,
      'the deadline of the invocation is no point in time',
    ],
    [
      { attemptDeadline: { seconds: 0n, nanos: 2_000_000_000 } },
      ATTEMPT,
      'the deadline of the invocation is no point in time',
    ],
    [
      { timeLeft: { seconds: -1n, nanos: 0 } },
      ATTEMPT,
      'the time the invocation says its attempt has left is negative',
    ],
    [{ client: undefined }, ATTEMPT, 'the invocation names no client identity'],
    [
      { exchangePattern: ExchangePattern.REQUEST_STREAM, payload: undefined },
      ATTEMPT,
      'the invocation of a request-stream carries no request',
    ],
    ...[
      ExchangePattern.EXCHANGE_PATTERN_UNSPECIFIED,
      99 as unknown as ExchangePattern,
      -1 as unknown as ExchangePattern,
    ].map((exchangePattern): [InvocationInit, typeof ATTEMPT, string] => [
      { exchangePattern },
      ATTEMPT,
      'the invocation names no exchange pattern this sdk knows',
    ]),
  ] satisfies [MessageInitShape<typeof InvocationSchema>, typeof ATTEMPT | undefined, string][])(
    'is unreadable, and names the attempt it can still fail, for case %#',
    (changes, attempt, fault) => {
      const result = unreadable(changes);
      expect(result.attempt).toEqual(attempt);
      expect(result.fault).toBe(fault);
    },
  );

  it('names the registration of an unreadable invocation when that is an id', () => {
    expect(unreadable({ op: 'Orders' }).regId).toBe(REG);
    expect(unreadable({ op: 'Orders', regId: 'x' }).regId).toBeUndefined();
  });
});
