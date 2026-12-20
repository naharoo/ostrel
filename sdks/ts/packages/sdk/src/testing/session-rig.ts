import { create, toBinary } from '@bufbuild/protobuf';
import { timestampFromMs } from '@bufbuild/protobuf/wkt';

import {
  channelHandler,
  channelOp,
  handlers,
  unaryHandler,
  unaryOp,
  type Declared,
  type Incoming,
  type Sender,
  type DeclaredErrors,
  type OpSpec,
} from '../ops.js';
import { handlerSetOf } from '../responder/handlers.js';
import type { Ctx } from '../responder/ctx.js';
import { DEFAULT_DRAIN_TIMEOUT_MS, type Draft } from '../responder/registration.js';
import { Registrations } from '../responder/registrations.js';
import { Responder, type ReadySignal } from '../responder/session.js';
import { Shutdown } from '../responder/shutdown.js';
import type { ServeError } from '../responder/serve-error.js';
import {
  AttemptRefSchema,
  CallStatusSchema,
  ExchangePattern,
  GetCallRequestSchema,
  OutcomeCode,
  SdkStatus,
  SessionServerFrameSchema,
  type AttemptRef,
  type CallStatus,
  type GetCallRequest,
  type SessionServerFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { FakeSession } from './fake-session.js';
import { FakeTokens } from './gateway-rig.js';
import { ManualTime } from './manual-time.js';
import { recordingLog, type RecordingLog } from './recording-log.js';

export const HASH = `sha256:${'a'.repeat(64)}`;
export const CREATE = 'acme.v1.Orders/Create';
export const CANCEL = 'acme.v1.Orders/Cancel';
export const QUOTE = 'acme.v1.Quotes/Price';
export const CHAT = 'acme.v1.Feed/Chat';
export const CALL = 'c_01890a5d-ac96-774b-bcce-b302099a8057';
export const CALL_TWO = 'c_01890a5d-ac96-774b-bcce-b302099a8059';
export const REG = 'r_01890a5d-ac96-774b-bcce-b302099a8058';
export const REG_TWO = 'r_01890a5d-ac96-774b-bcce-b302099a805a';
export const NOW_MS = 1_700_000_000_000;
/** How long a responder of the rig waits for the Welcome of a session the node opened. */
export const WELCOME_WAIT_MS = 10_000;

const NO_ERRORS: DeclaredErrors<never> = { decode: () => undefined, encode: (error) => error };

/** What a handler of the rig does; a test sets it. */
export interface Behaviour {
  run: (ctx: Ctx, request: GetCallRequest) => Promise<CallStatus | Declared<never>>;
}

/** What the channel op of a rig with a channel does, which a test scripts. */
export interface ChannelBehaviour {
  run: (ctx: Ctx, items: Incoming<GetCallRequest>, out: Sender<CallStatus>) => Promise<undefined>;
}

export function answered(callId: string): CallStatus {
  return create(CallStatusSchema, { callId });
}

export function ref(callId = CALL, attempt = 1): AttemptRef {
  return create(AttemptRefSchema, { callId, branch: '', attempt });
}

export function handlersOf(behaviour: Behaviour, ...ids: string[]) {
  return handlers(
    HASH,
    Uint8Array.from([1, 2, 3]),
    ids.map((id) => {
      const spec: OpSpec<GetCallRequest, CallStatus, never> = {
        id,
        contentHash: HASH,
        requestType: 'ostrel.gateway.v1.GetCallRequest',
        request: GetCallRequestSchema,
        response: CallStatusSchema,
        errors: NO_ERRORS,
      };
      return unaryHandler(unaryOp(spec), (ctx, request) => behaviour.run(ctx, request));
    }),
  );
}

export function draft(changes: Partial<Draft> = {}): Draft {
  return {
    group: 'billing',
    capacity: 2,
    drainTimeoutMs: DEFAULT_DRAIN_TIMEOUT_MS,
    labels: [],
    ...changes,
  };
}

export interface ReadyLog {
  readonly succeeded: { count: number };
  readonly failed: ServeError[];
  readonly signal: ReadySignal;
}

export function readyLog(): ReadyLog {
  const succeeded = { count: 0 };
  const failed: ServeError[] = [];
  return {
    succeeded,
    failed,
    signal: {
      succeed: () => {
        succeeded.count += 1;
      },
      fail: (error) => {
        failed.push(error);
      },
    },
  };
}

export interface ResponderRig {
  readonly manual: ManualTime;
  readonly tokens: FakeTokens;
  readonly log: RecordingLog;
  readonly behaviour: Behaviour;
  readonly channel: ChannelBehaviour;
  readonly responder: Responder;
  readonly registrations: Registrations;
  readonly stop: AbortController;
  readonly shutdown: Shutdown;
  readonly ready: ReadyLog;
  /** A Session with a node that has not yet said anything. */
  session(): FakeSession;
}

/** A responder of one registration (two where `drafts` says so) serving `Create` and `Cancel`, whose handler a test scripts. */
export function responderRig(
  drafts: Partial<Draft>[] = [{}],
  options: { readonly channel?: boolean } = {},
): ResponderRig {
  const manual = new ManualTime();
  const tokens = new FakeTokens();
  const log = recordingLog();
  const behaviour: Behaviour = {
    run: (_ctx, request) => Promise.resolve(answered(request.callId)),
  };
  const channel: ChannelBehaviour = { run: () => Promise.resolve(undefined) };
  const chat = channelHandler(
    channelOp<GetCallRequest, CallStatus, never>({
      id: CHAT,
      contentHash: HASH,
      requestType: 'ostrel.gateway.v1.GetCallRequest',
      request: GetCallRequestSchema,
      response: CallStatusSchema,
      errors: NO_ERRORS,
    }),
    (ctx, items, out) => channel.run(ctx, items, out),
  );
  const registrations = Registrations.of(
    drafts.map((changes, index) => ({
      draft: draft({ group: index === 0 ? 'billing' : 'shipping', ...changes }),
      set: handlerSetOf(
        index === 0
          ? options.channel === true
            ? handlersOf(behaviour, CREATE, CANCEL).and(
                handlers(HASH, Uint8Array.from([1, 2, 3]), [chat]),
              )
            : handlersOf(behaviour, CREATE, CANCEL)
          : handlersOf(behaviour, QUOTE),
      ),
    })),
  );
  const stop = new AbortController();
  const shutdown = new Shutdown(stop.signal, registrations.longestDrainTimeoutMs(), manual.time());
  const ready = readyLog();
  const responder = new Responder(
    { time: manual.time(), tokens, log, welcomeWaitMs: WELCOME_WAIT_MS },
    registrations,
    ready.signal,
  );
  return {
    manual,
    tokens,
    log,
    behaviour,
    channel,
    responder,
    registrations,
    stop,
    shutdown,
    ready,
    session: () => new FakeSession(),
  };
}

export function server(
  init: Parameters<typeof create<typeof SessionServerFrameSchema>>[1],
): SessionServerFrame {
  return create(SessionServerFrameSchema, init);
}

export function welcome(
  changes: {
    capabilities?: string[];
    heartbeatMs?: number;
    leaseMs?: number;
    gone?: { callId: string; attempt: number }[];
    sdkStatus?: SdkStatus;
    sessionId?: string;
  } = {},
): SessionServerFrame {
  return server({
    frame: {
      case: 'welcome',
      value: {
        sessionId: changes.sessionId ?? 's_1',
        nodeId: 'n_1',
        capabilities: changes.capabilities ?? ['drain_ack', 'progress', 'resume'],
        heartbeatInterval: {
          seconds: BigInt(Math.floor((changes.heartbeatMs ?? 10_000) / 1000)),
          nanos: 0,
        },
        leaseTtl: { seconds: BigInt(Math.floor((changes.leaseMs ?? 30_000) / 1000)), nanos: 0 },
        sdkStatus: changes.sdkStatus ?? SdkStatus.SUPPORTED,
        gone: (changes.gone ?? []).map((attempt) => ref(attempt.callId, attempt.attempt)),
      },
    },
  });
}

export function registered(regId = REG, regRef = 'registration'): SessionServerFrame {
  return server({ frame: { case: 'registered', value: { regRef, regId } } });
}

export function invocation(
  changes: {
    callId?: string;
    attempt?: number;
    op?: string;
    regId?: string;
    timeLeftMs?: number;
  } = {},
): SessionServerFrame {
  return server({
    frame: {
      case: 'invocation',
      value: {
        ref: ref(changes.callId ?? CALL, changes.attempt ?? 1),
        op: changes.op ?? CREATE,
        exchangePattern: ExchangePattern.REQUEST_RESPONSE,
        deadline: timestampFromMs(NOW_MS + 60_000),
        payload: toBinary(
          GetCallRequestSchema,
          create(GetCallRequestSchema, { callId: changes.callId ?? CALL }),
        ),
        client: { id: 'client-1' },
        regId: changes.regId ?? REG,
        ...(changes.timeLeftMs === undefined
          ? {}
          : {
              timeLeft: {
                seconds: BigInt(Math.floor(changes.timeLeftMs / 1000)),
                nanos: (changes.timeLeftMs % 1000) * 1_000_000,
              },
            }),
      },
    },
  });
}

export function resultAck(
  callId = CALL,
  accepted = true,
  retry = false,
  attempt = 1,
): SessionServerFrame {
  return server({
    frame: { case: 'resultAck', value: { ref: ref(callId, attempt), accepted, retry } },
  });
}

export function cancelFrame(
  callId = CALL,
  reason = 'caller gave up',
  attempt = 1,
): SessionServerFrame {
  return server({ frame: { case: 'cancel', value: { ref: ref(callId, attempt), reason } } });
}

/** The invocation of the channel op, whose first item the caller sends after it. */
export function chatInvocation(
  changes: { callId?: string; attempt?: number } = {},
): SessionServerFrame {
  return server({
    frame: {
      case: 'invocation',
      value: {
        ref: ref(changes.callId ?? CALL, changes.attempt ?? 1),
        op: CHAT,
        exchangePattern: ExchangePattern.CHANNEL,
        deadline: timestampFromMs(NOW_MS + 60_000),
        client: { id: 'client-1' },
        regId: REG,
        initialCredits: 4,
        initialCreditBytes: 4096n,
        stream: { windowItems: 4, maxItemBytes: 1000n, maxItems: 0n },
      },
    },
  });
}

export function itemOf(callId: string, seq: number, text: string): SessionServerFrame {
  return server({
    frame: {
      case: 'item',
      value: {
        ref: ref(callId),
        seq: BigInt(seq),
        payload: toBinary(GetCallRequestSchema, create(GetCallRequestSchema, { callId: text })),
      },
    },
  });
}

export function creditsOf(callId: string, items: number, bytes: number): SessionServerFrame {
  return server({
    frame: { case: 'streamCredits', value: { ref: ref(callId), items, bytes: BigInt(bytes) } },
  });
}

export function halfCloseOf(callId: string, seq: number): SessionServerFrame {
  return server({
    frame: { case: 'halfClose', value: { ref: ref(callId), seq: BigInt(seq) } },
  });
}

export function streamEndOf(callId: string): SessionServerFrame {
  return server({
    frame: {
      case: 'streamEnd',
      value: { ref: ref(callId), outcome: { code: OutcomeCode.CANCELLED, detailCode: 'X' } },
    },
  });
}
