import { create } from '@bufbuild/protobuf';
import type { Timestamp } from '@bufbuild/protobuf/wkt';

import { outcomeCodeFromWire, rejectReasonFromWire, type OutcomeCode } from '../codes.js';
import { groupNameError, isCallId } from '../ids.js';
import { SDK_NAME, SDK_VERSION } from '../runtime.js';
import type { AccessToken } from '../token.js';
import {
  AttemptHeartbeatSchema,
  AttemptRefSchema,
  AttemptState_State,
  DeregisterSchema,
  DrainSchema,
  ExchangePattern,
  GrantInvocationsSchema,
  HeartbeatSchema,
  HelloSchema,
  ProgressSchema,
  ReAuthSchema,
  SdkStatus,
  SessionClientFrameSchema,
  SessionCreditsSchema,
  SessionItemSchema,
  type AttemptRef as WireAttemptRef,
  type Identity as WireIdentity,
  type Invocation,
  type Register,
  type Resume,
  type SessionClientFrame,
  type SessionServerFrame,
  type StreamLimits,
  type Welcome,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import type { Duration } from '@bufbuild/protobuf/wkt';
import type { AttemptRef } from './attempt-ref.js';
import { Attributes, type AttributeKind } from './attributes.js';
import { ForwardedToken, Identity, type CallDetails, type Progress } from './ctx.js';
import { parseOpId, OpIdError } from './op-id.js';
import { resultOf, type Reported } from './reported.js';
import type { StreamKind, StreamStart } from './stream-start.js';
import { instanceOf, must } from '../must.js';

/** The protocol a responder speaks, which the path of the rpc names too. */
const PROTOCOL = 'ostrel.gateway.v1';

/** The optional features of the Gateway protocol the responder runtime uses. */
export const RESPONDER_CAPABILITIES: readonly string[] = [
  'drain_ack',
  'progress',
  'resume',
  'streams',
];

const REG_ID = /^r_[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const MAX_DATE_MS = 8.64e15;
const NANOS_PER_MS = 1_000_000;
const NANOS_PER_SECOND = 1_000_000_000;

function frame(
  init: Parameters<typeof create<typeof SessionClientFrameSchema>>[1],
): SessionClientFrame {
  return create(SessionClientFrameSchema, init);
}

export function hello(resume: Resume | undefined): SessionClientFrame {
  return frame({
    frame: {
      case: 'hello',
      value: create(HelloSchema, {
        sdk: SDK_NAME,
        sdkVersion: SDK_VERSION,
        protocol: PROTOCOL,
        capabilities: [...RESPONDER_CAPABILITIES],
        ...(resume === undefined ? {} : { resume }),
      }),
    },
  });
}

export function registerFrame(register: Register): SessionClientFrame {
  return frame({ frame: { case: 'register', value: register } });
}

export function grant(regId: string, n: number): SessionClientFrame {
  return frame({
    frame: { case: 'grant', value: create(GrantInvocationsSchema, { regId, n }) },
  });
}

export function wireAttempt(attempt: AttemptRef): WireAttemptRef {
  return create(AttemptRefSchema, {
    callId: attempt.callId,
    branch: attempt.branch,
    attempt: attempt.attempt,
  });
}

export function heartbeat(inFlight: readonly AttemptRef[]): SessionClientFrame {
  return frame({
    frame: {
      case: 'heartbeat',
      value: create(HeartbeatSchema, {
        inFlight: inFlight.map((attempt) =>
          create(AttemptHeartbeatSchema, { ref: wireAttempt(attempt) }),
        ),
      }),
    },
  });
}

/** The heartbeat that carries what one attempt reported, and no other attempt. */
export function progressHeartbeat(attempt: AttemptRef, progress: Progress): SessionClientFrame {
  return frame({
    frame: {
      case: 'heartbeat',
      value: create(HeartbeatSchema, {
        inFlight: [
          create(AttemptHeartbeatSchema, {
            ref: wireAttempt(attempt),
            progress: create(ProgressSchema, {
              ...(progress.percent === undefined ? {} : { percent: progress.percent }),
              message: progress.message,
            }),
          }),
        ],
      }),
    },
  });
}

export function resultFrame(attempt: AttemptRef, reported: Reported): SessionClientFrame {
  return frame({ frame: { case: 'result', value: resultOf(attempt, reported) } });
}

/** One item of a stream, which the responder writes to the channel `down`. */
export function streamItem(
  attempt: AttemptRef,
  seq: number,
  payload: Uint8Array,
): SessionClientFrame {
  return frame({
    frame: {
      case: 'item',
      value: create(SessionItemSchema, { ref: wireAttempt(attempt), seq: BigInt(seq), payload }),
    },
  });
}

/** What the responder grants its caller to send on the channel `up`, added to what it granted before. */
export function streamCredits(
  attempt: AttemptRef,
  items: number,
  bytes: number,
): SessionClientFrame {
  return frame({
    frame: {
      case: 'streamCredits',
      value: create(SessionCreditsSchema, {
        ref: wireAttempt(attempt),
        items,
        bytes: BigInt(bytes),
      }),
    },
  });
}

export function drain(): SessionClientFrame {
  return frame({ frame: { case: 'drain', value: create(DrainSchema) } });
}

export function deregister(regId: string): SessionClientFrame {
  return frame({ frame: { case: 'deregister', value: create(DeregisterSchema, { regId }) } });
}

export function reauth(token: AccessToken): SessionClientFrame {
  return frame({
    frame: { case: 'reauth', value: create(ReAuthSchema, { accessToken: token.expose() }) },
  });
}

/** How the node's frames fail to form a session a responder can serve. */
export class SessionViolation extends Error {
  override readonly name = 'SessionViolation';

  /** A `Drained` answering a `Drain` the responder never sent. */
  static drainedUnasked(): SessionViolation {
    return SessionViolation.unexpected('a Drained');
  }

  static unexpected(what: string): SessionViolation {
    return new SessionViolation(
      `the session carried ${what}, which a responder of unary ops never receives`,
    );
  }

  static welcomeTwice(): SessionViolation {
    return new SessionViolation('the node welcomed the session twice');
  }
}

/** What a frame of the node's says, once it is read. */
export type Served =
  | { readonly kind: 'welcome'; readonly welcomed: Welcomed }
  | { readonly kind: 'registered'; readonly regRef: string; readonly regId: string }
  | {
      readonly kind: 'register_failed';
      readonly regRef: string;
      readonly reason: string;
      readonly violations: readonly string[];
    }
  | { readonly kind: 'invocation'; readonly invoked: Invoked }
  | ({ readonly kind: 'unreadable_invocation' } & UnreadableInvocation)
  | {
      readonly kind: 'heartbeat_ack';
      readonly registrations: readonly { readonly regId: string; readonly live: boolean }[];
      readonly attempts: readonly {
        readonly attempt: AttemptRef;
        readonly status: AttemptStatus;
      }[];
    }
  | {
      readonly kind: 'result_ack';
      readonly attempt: AttemptRef;
      readonly accepted: boolean;
      readonly retry: boolean;
    }
  | { readonly kind: 'cancel'; readonly attempt: AttemptRef; readonly reason: string }
  | { readonly kind: 'reauthed' }
  | { readonly kind: 'go_away'; readonly reconnectAfterMs: number | undefined }
  /** The node claims no more invocations for the Session, and has sent every one it had claimed. */
  | { readonly kind: 'drained' }
  | {
      readonly kind: 'stream_item';
      readonly attempt: AttemptRef;
      readonly seq: number;
      readonly payload: Uint8Array;
    }
  | {
      readonly kind: 'stream_credits';
      readonly attempt: AttemptRef;
      readonly items: number;
      readonly bytes: number;
    }
  | { readonly kind: 'stream_half_close'; readonly attempt: AttemptRef; readonly seq: number }
  | {
      readonly kind: 'stream_end';
      readonly attempt: AttemptRef;
      readonly code: OutcomeCode;
      readonly detailCode: string;
    };

/** The state of an attempt, as a node reports it in a `HeartbeatAck`. */
export type AttemptStatus =
  | { readonly kind: 'running' }
  | { readonly kind: 'cancel_requested'; readonly reason: string }
  | { readonly kind: 'gone' };

/** What a `Welcome` tells the responder about the session it opened. */
export class Welcomed {
  constructor(
    readonly sessionId: string,
    readonly leaseTtlMs: number,
    readonly heartbeatIntervalMs: number,
    private readonly capabilities: readonly string[],
    readonly sdkStatus: 'supported' | 'deprecated' | 'unspecified',
    /** The attempts of a resumed session that ended while the responder was away. */
    readonly gone: readonly AttemptRef[],
  ) {}

  /** Whether the node lists a capability, which a responder uses only when it lists it too. */
  lists(capability: string): boolean {
    return this.capabilities.includes(capability);
  }
}

/** An invocation the runtime can run. */
export interface Invoked {
  /** The registration the node claimed the invocation for. */
  readonly regId: string;
  readonly op: string;
  readonly payload: Uint8Array;
  readonly details: CallDetails;
  /** What the attempt has left as the node told it, when the node tells it. */
  readonly timeLeftMs: number | undefined;
  /** What the invocation says about the channels of a streaming call; none for a unary one. */
  readonly stream: StreamStart | undefined;
}

/** An invocation the runtime cannot run, and the attempt it can still report as failed when it can tell which one it is. */
export interface UnreadableInvocation {
  readonly attempt: AttemptRef | undefined;
  /** The registration the invocation names, when it names one that is an id. */
  readonly regId: string | undefined;
  readonly fault: string;
}

/** What a frame of the node is called, where it is none of the two kinds that need no naming: a Welcome and no frame. */
function kindOf(
  wireFrame: Exclude<SessionServerFrame['frame'], { case: 'welcome' | undefined }>,
): string {
  switch (wireFrame.case) {
    case 'registered':
      return 'a Registered';
    case 'registerFailed':
      return 'a RegisterFailed';
    case 'invocation':
      return 'an Invocation';
    case 'heartbeatAck':
      return 'a HeartbeatAck';
    case 'resultAck':
      return 'a ResultAck';
    case 'cancel':
      return 'a CancelInvocation';
    case 'item':
      return 'an item';
    case 'streamCredits':
      return 'stream credits';
    case 'halfClose':
      return 'a half-close';
    case 'streamEnd':
      return 'a stream end';
    case 'reauthOk':
      return 'a ReAuthOk';
    case 'goAway':
      return 'a GoAway';
    case 'drained':
      return 'a Drained';
  }
}

function violation(message: string): SessionViolation {
  return new SessionViolation(message);
}

function positiveMs(duration: Duration | undefined): number | undefined {
  if (duration === undefined) {
    return undefined;
  }
  const ms = durationMs(duration);
  return ms !== undefined && ms > 0 ? ms : undefined;
}

/** The milliseconds of a duration, or nothing for a negative one. */
function durationMs(duration: Duration): number | undefined {
  if (duration.seconds < 0n || duration.nanos < 0) {
    return undefined;
  }
  return Number(duration.seconds) * 1000 + duration.nanos / NANOS_PER_MS;
}

/** The milliseconds since the epoch of a timestamp, or nothing for one that is no point in time. */
function timeMs(timestamp: Timestamp): number | undefined {
  if (timestamp.nanos < 0 || timestamp.nanos >= NANOS_PER_SECOND) {
    return undefined;
  }
  const ms = Number(timestamp.seconds) * 1000 + Math.floor(timestamp.nanos / NANOS_PER_MS);
  return Math.abs(ms) <= MAX_DATE_MS ? ms : undefined;
}

function welcomed(welcome: Welcome): Welcomed {
  if (welcome.sessionId === '') {
    throw violation('the Welcome names no session id');
  }
  const heartbeatIntervalMs = positiveMs(welcome.heartbeatInterval);
  if (heartbeatIntervalMs === undefined) {
    throw violation('the Welcome names no positive heartbeat interval');
  }
  const leaseTtlMs = positiveMs(welcome.leaseTtl);
  if (leaseTtlMs === undefined) {
    throw violation('the Welcome names no positive lease ttl');
  }
  const status =
    welcome.sdkStatus === SdkStatus.DEPRECATED
      ? 'deprecated'
      : welcome.sdkStatus === SdkStatus.SUPPORTED
        ? 'supported'
        : 'unspecified';
  return new Welcomed(
    welcome.sessionId,
    leaseTtlMs,
    heartbeatIntervalMs,
    welcome.capabilities,
    status,
    welcome.gone.map(attemptOf),
  );
}

/** The first frame of a session, which must be a `Welcome`. */
export function firstWelcome(first: SessionServerFrame): Welcomed {
  if (first.frame.case === undefined) {
    throw violation('a server frame of the session carries no frame');
  }
  if (first.frame.case !== 'welcome') {
    throw violation(`the session's first frame is ${kindOf(first.frame)}, not a Welcome`);
  }
  return welcomed(first.frame.value);
}

function regIdOf(named: string): string {
  if (!REG_ID.test(named)) {
    throw violation(`the session names \`${named}\`, which is no registration`);
  }
  return named;
}

/** The attempt a frame names, or the text it named it with when that is no attempt. */
function parseAttempt(named: WireAttemptRef): AttemptRef | string {
  const readable =
    isCallId(named.callId) &&
    (named.branch === '' || groupNameError(named.branch) === undefined) &&
    named.attempt >= 1;
  return readable
    ? { callId: named.callId, branch: named.branch, attempt: named.attempt }
    : `${named.callId}/${named.branch}/${String(named.attempt)}`;
}

function attemptOf(named: WireAttemptRef): AttemptRef {
  const parsed = parseAttempt(named);
  if (typeof parsed === 'string') {
    throw violation(`the session names \`${parsed}\`, which is no attempt`);
  }
  return parsed;
}

function attemptNamed(named: WireAttemptRef | undefined): AttemptRef {
  if (named === undefined) {
    throw violation('a frame of the session names no attempt');
  }
  return attemptOf(named);
}

function heartbeatAck(
  ack: Extract<SessionServerFrame['frame'], { case: 'heartbeatAck' }>['value'],
): Served {
  const registrations = ack.registrations.map((state) => ({
    regId: regIdOf(state.regId),
    live: state.live,
  }));
  const attempts = ack.attempts.map((state) => {
    const attempt = attemptNamed(state.ref);
    let status: AttemptStatus;
    switch (state.state) {
      case AttemptState_State.RUNNING:
        status = { kind: 'running' };
        break;
      case AttemptState_State.CANCEL_REQUESTED:
        status = { kind: 'cancel_requested', reason: state.cancelReason };
        break;
      case AttemptState_State.GONE:
        status = { kind: 'gone' };
        break;
      default:
        throw violation('a HeartbeatAck reports an attempt in a state this sdk cannot read');
    }
    return { attempt, status };
  });
  return { kind: 'heartbeat_ack', registrations, attempts };
}

function identityOf(identity: WireIdentity): Identity {
  const raw = Object.entries(identity.attributes);
  const fields = new Map<string, AttributeKind>();
  for (const [name, value] of raw) {
    const kind = value.kind;
    switch (kind.case) {
      case 'stringValue':
        fields.set(name, { kind: 'string', value: kind.value });
        break;
      case 'boolValue':
        fields.set(name, { kind: 'bool', value: kind.value });
        break;
      case 'intValue':
        fields.set(name, { kind: 'int', value: kind.value });
        break;
      case 'stringListValue':
        fields.set(name, { kind: 'stringList', value: kind.value.values });
        break;
      case undefined:
        break;
    }
  }
  return new Identity(
    identity.id,
    new Map(Object.entries(identity.labels)),
    raw.length === 0 ? undefined : new Attributes(fields),
  );
}

/** The kind of stream a pattern names, `null` for a unary one, and `undefined` for a number that names no pattern. */
function streamKindOf(pattern: ExchangePattern): StreamKind | null | undefined {
  switch (pattern) {
    case ExchangePattern.REQUEST_RESPONSE:
      return null;
    case ExchangePattern.REQUEST_STREAM:
      return 'requestStream';
    case ExchangePattern.STREAM_REQUEST:
      return 'streamRequest';
    case ExchangePattern.CHANNEL:
      return 'channel';
    default:
      return undefined;
  }
}

/** What the invocation of a streaming op says of its channels and the limits of its items; a node that told no limits imposes none. */
function streamStart(
  kind: StreamKind,
  carriesPayload: boolean,
  credits: number,
  creditBytes: bigint,
  limits: StreamLimits | undefined,
): StreamStart {
  const maxItems =
    limits === undefined || limits.maxItems === 0n ? undefined : Number(limits.maxItems);
  return {
    kind,
    firstItemCarried: kind !== 'requestStream' && carriesPayload,
    credits,
    creditBytes: Number(creditBytes),
    maxItemBytes: limits === undefined ? Number.POSITIVE_INFINITY : Number(limits.maxItemBytes),
    maxItems,
  };
}

function nonEmpty(text: string): string | undefined {
  return text === '' ? undefined : text;
}

function invokedFrom(invocation: Invocation): Served {
  const namedRegistration = REG_ID.test(invocation.regId) ? invocation.regId : undefined;
  const unreadable = (attempt: AttemptRef | undefined, fault: string): Served => ({
    kind: 'unreadable_invocation',
    attempt,
    regId: namedRegistration,
    fault,
  });
  if (invocation.ref === undefined) {
    return unreadable(undefined, 'the invocation names no attempt');
  }
  const parsed = parseAttempt(invocation.ref);
  if (typeof parsed === 'string') {
    return unreadable(undefined, `the invocation names \`${parsed}\`, which is no attempt`);
  }
  const attempt = parsed;
  try {
    parseOpId(invocation.op);
  } catch (error) {
    must(error, instanceOf(OpIdError));
    return unreadable(attempt, `the invocation names \`${invocation.op}\`, which is no op id`);
  }
  if (namedRegistration === undefined) {
    return unreadable(
      attempt,
      `the invocation names \`${invocation.regId}\`, which is no registration id`,
    );
  }
  if (invocation.deadline === undefined) {
    return unreadable(attempt, 'the invocation carries no deadline');
  }
  let deadlineMs = timeMs(invocation.deadline);
  if (deadlineMs === undefined) {
    return unreadable(attempt, 'the deadline of the invocation is no point in time');
  }
  let attemptDeadlineMs: number | undefined;
  if (invocation.attemptDeadline !== undefined) {
    attemptDeadlineMs = timeMs(invocation.attemptDeadline);
    if (attemptDeadlineMs === undefined) {
      return unreadable(attempt, 'the deadline of the invocation is no point in time');
    }
    deadlineMs = Math.min(deadlineMs, attemptDeadlineMs);
  }
  let timeLeftMs: number | undefined;
  if (invocation.timeLeft !== undefined) {
    timeLeftMs = durationMs(invocation.timeLeft);
    if (timeLeftMs === undefined) {
      return unreadable(attempt, 'the time the invocation says its attempt has left is negative');
    }
  }
  if (invocation.client === undefined) {
    return unreadable(attempt, 'the invocation names no client identity');
  }
  const kind = streamKindOf(invocation.exchangePattern);
  if (kind === undefined) {
    return unreadable(attempt, 'the invocation names no exchange pattern this sdk knows');
  }
  let stream: StreamStart | undefined;
  if (kind !== null) {
    if (kind === 'requestStream' && invocation.payload === undefined) {
      return unreadable(attempt, 'the invocation of a request-stream carries no request');
    }
    stream = streamStart(
      kind,
      invocation.payload !== undefined,
      invocation.initialCredits,
      invocation.initialCreditBytes,
      invocation.stream,
    );
  }
  const { trace } = invocation;
  const token = nonEmpty(invocation.forwardedToken);
  return {
    kind: 'invocation',
    invoked: {
      regId: namedRegistration,
      op: invocation.op,
      payload: invocation.payload ?? new Uint8Array(),
      timeLeftMs,
      stream,
      details: {
        attempt,
        deadlineMs,
        attemptDeadlineMs,
        declaredErrors: invocation.declaredErrors,
        requestType: invocation.requestType,
        responseType: invocation.responseType,
        idempotencyKey: nonEmpty(invocation.idempotencyKey),
        metadata: new Map(Object.entries(invocation.metadata)),
        client: identityOf(invocation.client),
        user:
          invocation.user === undefined || invocation.user.id === ''
            ? undefined
            : identityOf(invocation.user),
        tenant: invocation.tenant,
        forwardedToken: token === undefined ? undefined : new ForwardedToken(token),
        trace:
          trace === undefined
            ? undefined
            : {
                traceparent: trace.traceparent,
                tracestate: trace.tracestate,
                baggage: trace.baggage,
              },
      },
    },
  };
}

/** The frame of the node, read, or the {@link SessionViolation} that says it breaks the protocol. */
export function served(received: SessionServerFrame): Served {
  const { frame: body } = received;
  switch (body.case) {
    case undefined:
      throw violation('a server frame of the session carries no frame');
    case 'welcome':
      return { kind: 'welcome', welcomed: welcomed(body.value) };
    case 'registered':
      return {
        kind: 'registered',
        regRef: body.value.regRef,
        regId: regIdOf(body.value.regId),
      };
    case 'registerFailed':
      return {
        kind: 'register_failed',
        regRef: body.value.regRef,
        reason: rejectReasonFromWire(body.value.reason) ?? 'REJECT_REASON_UNSPECIFIED',
        violations: body.value.violations,
      };
    case 'invocation':
      return invokedFrom(body.value);
    case 'heartbeatAck':
      return heartbeatAck(body.value);
    case 'resultAck':
      return {
        kind: 'result_ack',
        attempt: attemptNamed(body.value.ref),
        accepted: body.value.accepted,
        retry: body.value.retry,
      };
    case 'cancel':
      return {
        kind: 'cancel',
        attempt: attemptNamed(body.value.ref),
        reason: body.value.reason,
      };
    case 'reauthOk':
      return { kind: 'reauthed' };
    case 'goAway': {
      const wait = body.value.reconnectAfter;
      return {
        kind: 'go_away',
        reconnectAfterMs: wait === undefined ? undefined : durationMs(wait),
      };
    }
    case 'drained':
      return { kind: 'drained' };
    case 'item':
      return {
        kind: 'stream_item',
        attempt: attemptNamed(body.value.ref),
        seq: Number(body.value.seq),
        payload: body.value.payload,
      };
    case 'streamCredits':
      return {
        kind: 'stream_credits',
        attempt: attemptNamed(body.value.ref),
        items: body.value.items,
        bytes: Number(body.value.bytes),
      };
    case 'halfClose':
      return {
        kind: 'stream_half_close',
        attempt: attemptNamed(body.value.ref),
        seq: Number(body.value.seq),
      };
    case 'streamEnd': {
      const attempt = attemptNamed(body.value.ref);
      const { outcome } = body.value;
      return {
        kind: 'stream_end',
        attempt,
        code:
          outcome === undefined
            ? 'STREAM_INTERRUPTED'
            : (outcomeCodeFromWire(outcome.code) ?? 'STREAM_INTERRUPTED'),
        detailCode: outcome?.detailCode ?? '',
      };
    }
  }
}
