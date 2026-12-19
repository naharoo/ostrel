import { create } from '@bufbuild/protobuf';

import type { RpcCode } from '../wire/grpc.js';
import {
  ResumeSchema,
  type SessionClientFrame,
  type SessionServerFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import type { SessionBroken } from '../wire/session-stream.js';
import { SessionEnd } from '../wire/session-stream.js';
import { isElapsed, waits, type Time } from '../time.js';
import { must } from '../must.js';
import { isTokenError, type AccessToken, type TokenError } from '../token.js';
import type { Tokens } from '../wire/gateway.js';
import type { AttemptRef } from './attempt-ref.js';
import { Attempts } from './attempts.js';
import type { Cancelled } from './ctx.js';
import {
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
  SessionViolation,
  streamCredits,
  streamItem,
  wireAttempt,
  type AttemptStatus,
  type Invoked,
  type Served,
  type UnreadableInvocation,
  type Welcomed,
} from './frames.js';
import type { Log } from './log.js';
import { Notify } from './notify.js';
import { ChargeError, type Registrations } from './registrations.js';
import { ServeError } from './serve-error.js';
import type { Shutdown } from './shutdown.js';

const PROGRESS = 'progress';
const DRAIN_ACK = 'drain_ack';
const RESUME = 'resume';

/** How long a responder that finished draining waits for the node to end the stream it wrote its last frames to. */
export const SETTLE_MS = 2_000;

/** The Session as the responder reads and writes it. */
export interface SessionPort {
  next(): Promise<SessionServerFrame>;
  send(frame: SessionClientFrame): void;
  roomForStreams(): number;
  moreRoom(): Promise<void>;
  finish(): void;
  endedBy(): Promise<SessionBroken>;
}

/** Why a Session stopped carrying frames, with nothing wrong in what it carried. */
export type Broken =
  | { readonly kind: 'rpc'; readonly code: RpcCode; readonly message: string }
  | { readonly kind: 'closed' }
  | { readonly kind: 'silent'; readonly withoutAFrameMs: number }
  | { readonly kind: 'stalled' }
  | { readonly kind: 'registration_lost' }
  /** The node opened the session and sent no Welcome within the wait. */
  | { readonly kind: 'no_welcome'; readonly waitedMs: number };

export function describeBroken(broken: Broken): string {
  switch (broken.kind) {
    case 'rpc':
      return `the node ended the session ${broken.code}: ${broken.message}`;
    case 'closed':
      return 'the node closed the session';
    case 'silent':
      return `the node sent no frame for ${String(Math.floor(broken.withoutAFrameMs / 1000))}s, so it is gone`;
    case 'stalled':
      return 'the node stopped reading the session';
    case 'registration_lost':
      return 'the node no longer holds the registration';
    case 'no_welcome':
      return `the node opened the session and sent no Welcome within ${String(Math.floor(broken.waitedMs / 1000))}s`;
  }
}

/** How a Session ended, which decides what the responder does next. */
export type Ended =
  /** The responder shut down in order, and the node knows. */
  | { readonly kind: 'drained' }
  /** The node asks the responder to continue elsewhere. */
  | { readonly kind: 'go_away'; readonly waitMs: number }
  | { readonly kind: 'broken'; readonly broken: Broken }
  /** What no other node would answer differently. */
  | { readonly kind: 'failed'; readonly error: ServeError };

/** Carries an {@link Ended} out of the middle of a Session. */
class Exit extends Error {
  constructor(readonly ended: Ended) {
    super('the session ended');
  }
}

function violated(violation: SessionViolation): Exit {
  return new Exit({
    kind: 'failed',
    error: ServeError.violated(violation.message),
  });
}

/** What a Session is opened with: the `Hello`, and whether it asks the node to resume the last Session. */
export interface Opening {
  readonly hello: SessionClientFrame;
  readonly resuming: boolean;
}

/** Tells the program waiting for the responder that the node holds every registration, or why it never will. */
export interface ReadySignal {
  succeed(): void;
  fail(error: ServeError): void;
}

type Event =
  | { readonly kind: 'frame'; readonly frame: SessionServerFrame }
  | { readonly kind: 'end'; readonly broken: SessionBroken }
  | { readonly kind: 'token'; readonly token: AccessToken | TokenError }
  /** What the fetch of a token failed with that is no token error, which is a bug of the runtime and is thrown on. */
  | { readonly kind: 'bug'; readonly error: unknown };

interface Draining {
  pending: { index: number; dueMs: number }[];
  expired: number[];
  /** Whether the node said it claims nothing more for the Session and has sent what it had claimed. */
  drained: boolean;
}

/** What one open Session knows that the responder does not keep. */
interface Live {
  readonly port: SessionPort;
  readonly welcomed: Welcomed;
  draining: Draining | undefined;
  lastHeardMs: number;
}

interface PreviousSession {
  readonly id: string;
  readonly resumable: boolean;
}

export interface ResponderDeps {
  readonly time: Time;
  readonly tokens: Tokens;
  readonly log: Log;
  /** How long a session the node opened may go without its Welcome. */
  readonly welcomeWaitMs: number;
}

function isToken(token: AccessToken | TokenError): token is AccessToken {
  return 'expose' in token;
}

/** The responder: what outlives any one Session, its registrations, its credits and the attempts it runs. */
export class Responder {
  readonly #time: Time;
  readonly #tokens: Tokens;
  readonly #log: Log;
  readonly #welcomeWaitMs: number;
  readonly #registrations: Registrations;
  readonly #attempts: Attempts;
  #previous: PreviousSession | undefined;
  #registeredInLastSession = false;
  #ready: ReadySignal | undefined;
  /** What wakes the loop of the Session that is open. */
  readonly #wake = new Notify();

  constructor(deps: ResponderDeps, registrations: Registrations, ready: ReadySignal | undefined) {
    this.#time = deps.time;
    this.#tokens = deps.tokens;
    this.#log = deps.log;
    this.#welcomeWaitMs = deps.welcomeWaitMs;
    this.#registrations = registrations;
    this.#ready = ready;
    this.#attempts = new Attempts(deps.time, deps.log);
    this.#attempts.progressWake.link(this.#wake);
    this.#attempts.finishedWake.link(this.#wake);
  }

  /** The responder ended, which a program still waiting for it to be registered is told, with the reason. */
  notReady(ended: ServeError | undefined): void {
    const ready = this.#ready;
    this.#ready = undefined;
    ready?.fail(ended ?? ServeError.stoppedBeforeReady());
  }

  hasAttempts(): boolean {
    return !this.#attempts.isEmpty();
  }

  /** Whether the last Session got as far as holding every registration, which is what a failure to open the next is counted from. */
  wasRegistered(): boolean {
    return this.#registeredInLastSession;
  }

  /** What the next Session is opened with. */
  opening(): Opening {
    const resume = this.#resume();
    return { resuming: resume !== undefined, hello: hello(resume) };
  }

  /** What reconnecting names to resume, once a node listed the capability and the responder holds a registration. */
  #resume(): ReturnType<typeof create<typeof ResumeSchema>> | undefined {
    const previous = this.#previous;
    if (previous?.resumable !== true) {
      return undefined;
    }
    const registrations = this.#registrations.resumed();
    if (registrations.length === 0) {
      return undefined;
    }
    return create(ResumeSchema, {
      previousSessionId: previous.id,
      registrations,
      inFlight: this.#attempts.inFlight().map(wireAttempt),
    });
  }

  async serveSession(port: SessionPort, resuming: boolean, shutdown: Shutdown): Promise<Ended> {
    this.#registeredInLastSession = false;
    const inbox: Event[] = [];
    const reading = this.#read(port, inbox);
    let ended: Ended;
    try {
      ended = await this.#carry(port, inbox, resuming, shutdown);
    } catch (error) {
      if (!(error instanceof Exit)) {
        throw error;
      }
      ended = error.ended;
    }
    this.#attempts.abortStreams();
    if (ended.kind === 'broken' && ended.broken.kind === 'closed') {
      ended = { kind: 'broken', broken: await port.endedBy() };
    }
    await reading.stop();
    return ended;
  }

  /** Reads the frames of the Session into the inbox, in order, until the Session carries no more. */
  #read(port: SessionPort, inbox: Event[]): { stop(): Promise<void> } {
    const state = { live: true };
    const done = (async () => {
      while (state.live) {
        try {
          inbox.push({ kind: 'frame', frame: await port.next() });
        } catch (error) {
          inbox.push({
            kind: 'end',
            broken: error instanceof SessionEnd ? error.broken : { kind: 'closed' },
          });
          this.#wake.notify();
          return;
        }
        this.#wake.notify();
      }
    })();
    return {
      stop: async () => {
        state.live = false;
        await Promise.race([done, Promise.resolve()]);
      },
    };
  }

  async #carry(
    port: SessionPort,
    inbox: Event[],
    resuming: boolean,
    shutdown: Shutdown,
  ): Promise<Ended> {
    let first: Event;
    try {
      first = await this.#time.timeout(waits.sessionWelcome, this.#welcomeWaitMs, () =>
        this.#nextEvent(inbox),
      );
    } catch (error) {
      must(error, isElapsed);
      this.#wake.cancelWait();
      throw new Exit({
        kind: 'broken',
        broken: { kind: 'no_welcome', waitedMs: this.#welcomeWaitMs },
      });
    }
    if (first.kind === 'end') {
      throw new Exit({ kind: 'broken', broken: first.broken });
    }
    if (first.kind !== 'frame') {
      throw new Exit({ kind: 'broken', broken: { kind: 'closed' } });
    }
    let welcomed: Welcomed;
    try {
      welcomed = firstWelcome(first.frame);
    } catch (error) {
      if (error instanceof SessionViolation) {
        throw violated(error);
      }
      throw error;
    }
    const live: Live = {
      port,
      welcomed,
      draining: undefined,
      lastHeardMs: this.#time.now(),
    };
    this.#begin(live, resuming);
    try {
      await this.#exchange(live, inbox, shutdown, resuming);
    } catch (error) {
      if (error instanceof Exit && error.ended.kind === 'drained') {
        await this.#settle(live, inbox);
      }
      throw error;
    }
    throw new Error('a session loop returns only by ending');
  }

  async #nextEvent(inbox: Event[]): Promise<Event> {
    for (;;) {
      const event = inbox.shift();
      if (event !== undefined) {
        return event;
      }
      await this.#wake.wait();
    }
  }

  /** Closes what the responder writes and waits for the node to end its side, so the last frames are on the wire. */
  async #settle(live: Live, inbox: Event[]): Promise<void> {
    live.port.finish();
    const ended = async (): Promise<void> => {
      for (;;) {
        const event = await this.#nextEvent(inbox);
        if (event.kind === 'end') {
          return;
        }
      }
    };
    try {
      await this.#time.timeout(waits.settle, SETTLE_MS, ended);
    } catch {
      this.#wake.cancelWait();
    }
  }

  /** What a welcomed Session starts with: the node's view of the attempts, no credits, and a registration for each one the node does not re-bind. */
  #begin(live: Live, resuming: boolean): void {
    const { welcomed } = live;
    if (welcomed.sdkStatus === 'deprecated') {
      this.#log.write('warn', 'the node serves this sdk release only as deprecated');
    }
    this.#previous = { id: welcomed.sessionId, resumable: welcomed.lists(RESUME) };
    this.#registrations.newSession();
    for (const attempt of welcomed.gone) {
      this.#attempts.gone(attempt);
    }
    const registers =
      resuming && welcomed.lists(RESUME)
        ? this.#registrations.unboundRegisters()
        : this.#registrations.freshRegisters();
    for (const register of registers) {
      this.#send(live, registerFrame(register));
    }
  }

  #send(live: Live, frame: SessionClientFrame): void {
    try {
      live.port.send(frame);
    } catch (error) {
      if (error instanceof SessionEnd) {
        throw new Exit({ kind: 'broken', broken: error.broken });
      }
      throw error;
    }
  }

  async #exchange(
    live: Live,
    inbox: Event[],
    shutdown: Shutdown,
    resuming: boolean,
  ): Promise<never> {
    const intervalMs = live.welcomed.heartbeatIntervalMs;
    this.#attempts.resendWithin(intervalMs);
    const time = this.#time;
    let nextBeatMs = time.now() + intervalMs;
    // What stopped while this responder had no Session is told by the first heartbeat, which cannot wait an
    // interval. It waits for the node to confirm the registrations and for their credits to be granted, because a
    // heartbeat advertises the credits the responder holds, and one written before them leaves the responder
    // advertising none until the next.
    let firstBeatOwed = resuming;
    let authenticatedWith: string | undefined;
    try {
      authenticatedWith = (await this.#tokens.token()).expose();
    } catch {
      authenticatedWith = undefined;
    }
    let renewalOutstanding = false;
    shutdown.onRequested(() => {
      this.#wake.notify();
    });
    for (;;) {
      if (live.draining === undefined && shutdown.requestedAtMs !== undefined) {
        this.#send(live, drain());
        live.draining = {
          pending: this.#registrations.drainDeadlines(shutdown.requestedAtMs),
          expired: [],
          drained: false,
        };
      }
      this.#attempts.retryDue(time.now());
      this.#flush(live);
      if (firstBeatOwed && this.#registrations.allConfirmed()) {
        firstBeatOwed = false;
        this.#beat(live);
        nextBeatMs = time.now() + intervalMs;
      }
      if (this.#nodeDoneSending(live) && this.#attempts.isEmpty()) {
        throw new Exit(this.#finish(live, undefined));
      }
      const event = inbox.shift();
      if (event !== undefined) {
        if (event.kind === 'end') {
          throw new Exit({ kind: 'broken', broken: event.broken });
        }
        if (event.kind === 'bug') {
          throw must(event.error, isTokenError);
        }
        if (event.kind === 'token') {
          renewalOutstanding = false;
          authenticatedWith = this.#reauthenticate(event.token, live, authenticatedWith);
        } else {
          live.lastHeardMs = time.now();
          let read: Served;
          try {
            read = served(event.frame);
          } catch (error) {
            if (error instanceof SessionViolation) {
              throw violated(error);
            }
            throw error;
          }
          this.#handle(read, live);
        }
        continue;
      }
      if (time.now() >= nextBeatMs) {
        this.#beat(live);
        nextBeatMs = time.now() + intervalMs;
        if (!renewalOutstanding) {
          renewalOutstanding = true;
          void this.#tokens.token().then(
            (token) => {
              inbox.push({ kind: 'token', token });
              this.#wake.notify();
            },
            (error: unknown) => {
              inbox.push(
                isTokenError(error) ? { kind: 'token', token: error } : { kind: 'bug', error },
              );
              this.#wake.notify();
            },
          );
        }
        continue;
      }
      const drainDueMs = live.draining?.pending.reduce(
        (earliest, { dueMs }) => Math.min(earliest, dueMs),
        Number.POSITIVE_INFINITY,
      );
      if (
        drainDueMs !== undefined &&
        drainDueMs !== Number.POSITIVE_INFINITY &&
        drainDueMs <= time.now()
      ) {
        const ended = this.#drainExpired(live);
        if (ended !== undefined) {
          throw new Exit(ended);
        }
        continue;
      }
      await this.#sleep(live, shutdown, nextBeatMs, drainDueMs);
    }
  }

  /** Waits until something the loop acts on happens: a frame, a handler finishing, a due moment, a shutdown or room on the connection. */
  async #sleep(
    live: Live,
    shutdown: Shutdown,
    nextBeatMs: number,
    drainDueMs: number | undefined,
  ): Promise<void> {
    const time = this.#time;
    const now = time.now();
    const timers = new AbortController();
    const waiting: Promise<unknown>[] = [this.#wake.wait()];
    const sleep = (wait: typeof waits.sessionHeartbeat, untilMs: number): void => {
      waiting.push(time.sleepUntil(wait, untilMs, timers.signal).catch(() => undefined));
    };
    sleep(waits.sessionHeartbeat, nextBeatMs);
    if (this.#registrations.allConfirmed()) {
      const progressDue = this.#attempts.nextProgressDue(now);
      if (progressDue !== undefined) {
        sleep(waits.progress, progressDue);
      }
    }
    const retryDue = this.#attempts.nextRetryDue();
    if (retryDue !== undefined) {
      sleep(waits.resultRetry, retryDue);
    }
    if (drainDueMs !== undefined && drainDueMs !== Number.POSITIVE_INFINITY) {
      sleep(waits.drain, drainDueMs);
    }
    if (this.#registrations.allConfirmed() && this.#attempts.hasStreamBacklog()) {
      waiting.push(live.port.moreRoom());
    }
    if (live.draining === undefined) {
      waiting.push(shutdown.requested());
    }
    await Promise.race(waiting);
    timers.abort();
    this.#wake.cancelWait();
  }

  #nodeDoneSending(live: Live): boolean {
    const { draining } = live;
    return draining !== undefined && (draining.drained || !live.welcomed.lists(DRAIN_ACK));
  }

  /**
   * The registrations whose drain timeout came have their handlers stopped. The Session ends once no attempt is left
   * that a registration still waiting for its handlers owns and the node is done sending invocations, or when the
   * longest drain timeout comes, whatever the node said.
   */
  #drainExpired(live: Live): Ended | undefined {
    const { draining } = live;
    if (draining === undefined) {
      return undefined;
    }
    const now = this.#time.now();
    draining.expired.push(
      ...draining.pending.filter(({ dueMs }) => dueMs <= now).map(({ index }) => index),
    );
    draining.pending = draining.pending.filter(({ dueMs }) => dueMs > now);
    const everyoneExpired = draining.pending.length === 0;
    const expired = [...draining.expired];
    this.#attempts.stopForDrain(
      (attempt) => everyoneExpired || this.#registrations.ownedBy(expired, attempt),
    );
    let flushed: Ended | undefined;
    try {
      this.#flush(live);
    } catch (error) {
      if (!(error instanceof Exit)) {
        throw error;
      }
      flushed = error.ended;
    }
    const waiting = this.#attempts
      .inFlight()
      .some((attempt) => !this.#registrations.ownedBy(expired, attempt));
    return everyoneExpired || (!waiting && this.#nodeDoneSending(live))
      ? this.#finish(live, flushed)
      : undefined;
  }

  /** Writes what is due: stream frames, results, then the credits each registration's capacity leaves free, then progress. Nothing is written until the node holds every registration. */
  #flush(live: Live): void {
    if (!this.#registrations.allConfirmed()) {
      return;
    }
    for (const { attempt, frame } of this.#attempts.takeStreamFrames(live.port.roomForStreams())) {
      this.#send(
        live,
        frame.kind === 'item'
          ? streamItem(attempt, frame.seq, frame.payload)
          : streamCredits(attempt, frame.items, frame.bytes),
      );
    }
    for (const { attempt, reported } of this.#attempts.dueResults()) {
      this.#send(live, resultFrame(attempt, reported));
    }
    if (live.draining === undefined) {
      for (const { regId, n } of this.#registrations.grants(this.#attempts.inFlight())) {
        this.#send(live, grant(regId, n));
      }
    }
    for (const { attempt, progress } of this.#attempts.dueProgress(this.#time.now())) {
      if (live.welcomed.lists(PROGRESS)) {
        this.#send(live, progressHeartbeat(attempt, progress));
      }
    }
  }

  /** The end of a drain: every registration is given up and the Session closed, unless writing failed. */
  #finish(live: Live, written: Ended | undefined): Ended {
    if (written !== undefined) {
      return written;
    }
    try {
      for (const regId of this.#registrations.regIds()) {
        this.#send(live, deregister(regId));
      }
    } catch (error) {
      if (error instanceof Exit) {
        return error.ended;
      }
      throw error;
    }
    return { kind: 'drained' };
  }

  #beat(live: Live): void {
    const silentMs = this.#time.now() - live.lastHeardMs;
    if (silentMs >= live.welcomed.leaseTtlMs) {
      throw new Exit({ kind: 'broken', broken: { kind: 'silent', withoutAFrameMs: silentMs } });
    }
    this.#send(live, heartbeat(this.#attempts.inFlight()));
  }

  /** Tells the node of a token the client renewed since the Session was authenticated. */
  #reauthenticate(
    token: AccessToken | TokenError,
    live: Live,
    authenticatedWith: string | undefined,
  ): string | undefined {
    if (!isToken(token)) {
      this.#log.write('warn', `the session could not be re-authenticated: ${token.message}`);
      return authenticatedWith;
    }
    if (authenticatedWith === token.expose()) {
      return authenticatedWith;
    }
    this.#send(live, reauth(token));
    return token.expose();
  }

  #handle(read: Served, live: Live): void {
    switch (read.kind) {
      case 'welcome':
        throw violated(SessionViolation.welcomeTwice());
      case 'registered':
        this.#registered(read.regRef, read.regId);
        return;
      case 'register_failed':
        throw this.#refused(live, read.regRef, read.reason, read.violations);
      case 'invocation':
        this.#invoked(read.invoked);
        return;
      case 'unreadable_invocation':
        this.#unreadable(read);
        return;
      case 'heartbeat_ack':
        this.#acked(read.registrations, read.attempts);
        return;
      case 'result_ack': {
        const answer = this.#attempts.acknowledged(read.attempt, {
          accepted: read.accepted,
          retry: read.retry,
        });
        if (answer === 'refused') {
          this.#log.write(
            'info',
            `the node refused the result of the attempt of ${read.attempt.callId} for good`,
          );
        } else if (answer === 'unknown') {
          this.#log.write(
            'debug',
            `the node answered a result this responder holds none of, for ${read.attempt.callId}`,
          );
        }
        return;
      }
      case 'cancel':
        this.#attempts.stop(read.attempt, { kind: 'requested', reason: read.reason });
        return;
      case 'reauthed':
        this.#log.write('debug', "the node renewed the session's authentication");
        return;
      case 'go_away':
        throw new Exit({ kind: 'go_away', waitMs: read.reconnectAfterMs ?? 0 });
      case 'stream_item':
        this.#attempts.streamItem(read.attempt, read.seq, read.payload);
        return;
      case 'stream_credits':
        this.#attempts.streamCredits(read.attempt, read.items, read.bytes);
        return;
      case 'stream_half_close':
        this.#attempts.streamHalfClose(read.attempt, read.seq);
        return;
      case 'stream_end':
        this.#attempts.stop(read.attempt, {
          kind: 'stream_ended',
          code: read.code,
          detailCode: read.detailCode,
        });
        return;
      case 'drained':
        if (live.draining === undefined) {
          throw violated(SessionViolation.drainedUnasked());
        }
        live.draining.drained = true;
        return;
    }
  }

  /** The node holds a registration: once it holds every one the responder is ready. */
  #registered(regRef: string, regId: string): void {
    const heldEveryRegistration = this.#registrations.allConfirmed();
    const index = this.#registrations.confirm(regRef, regId);
    if (index === undefined) {
      this.#log.write(
        'debug',
        `the node registered \`${regRef}\`, which this responder never asked for`,
      );
      return;
    }
    this.#log.write(
      'info',
      `the responder is registered in the group \`${this.#registrations.group(index) ?? ''}\` as ${regId}`,
    );
    if (!heldEveryRegistration && this.#registrations.allConfirmed()) {
      this.#registeredInLastSession = true;
      this.#attempts.resendAll();
      const ready = this.#ready;
      this.#ready = undefined;
      ready?.succeed();
    }
  }

  /** A registration the node refused ends the responder, and the ones it accepted are given up, so that a responder never serves fewer ops than its program asked for. */
  #refused(live: Live, regRef: string, reason: string, violations: readonly string[]): Exit {
    try {
      for (const regId of this.#registrations.confirmedIds()) {
        this.#send(live, deregister(regId));
      }
    } catch (error) {
      if (!(error instanceof Exit)) {
        throw error;
      }
    }
    const refused = this.#registrations.refused(regRef);
    const error =
      refused !== undefined && this.#registrations.length > 1
        ? ServeError.oneRegistrationRefused(refused.contract, refused.group, reason, violations)
        : ServeError.registrationRefused(reason, violations);
    return new Exit({ kind: 'failed', error });
  }

  #charged(regId: string | undefined, attempt: AttemptRef | undefined): number | undefined {
    try {
      return this.#registrations.charge(regId, attempt);
    } catch (error) {
      if (!(error instanceof ChargeError)) {
        throw error;
      }
      if (error.kind === 'unrequested') {
        throw violated(new SessionViolation(error.message));
      }
      if (error.kind === 'unknown') {
        this.#log.write('warn', 'an invocation names a registration this responder does not hold');
      }
      return undefined;
    }
  }

  #invoked(invoked: Invoked): void {
    const { attempt } = invoked.details;
    const index = this.#charged(invoked.regId, attempt);
    try {
      if (index === undefined) {
        this.#attempts.reportUnrunnable(attempt, 'unknown_registration');
        return;
      }
      const handler = this.#registrations.handler(index, invoked.op);
      if (handler === undefined) {
        this.#attempts.reportUnrunnable(attempt, 'no_handler');
      } else {
        this.#attempts.start(invoked, handler);
      }
    } catch (error) {
      this.#log.write('warn', `an invocation was ignored: ${(error as Error).message}`);
    }
  }

  #unreadable(unreadable: UnreadableInvocation): void {
    const index = this.#charged(unreadable.regId, unreadable.attempt);
    if (unreadable.attempt === undefined) {
      this.#log.write('warn', `an invocation was dropped: ${unreadable.fault}`);
      return;
    }
    const failed =
      index === undefined && unreadable.regId !== undefined
        ? 'unknown_registration'
        : 'unreadable_invocation';
    try {
      this.#attempts.reportUnrunnable(unreadable.attempt, failed);
    } catch (error) {
      this.#log.write('warn', `an invocation was ignored: ${(error as Error).message}`);
    }
  }

  #acked(
    registrations: readonly { readonly regId: string; readonly live: boolean }[],
    attempts: readonly { readonly attempt: AttemptRef; readonly status: AttemptStatus }[],
  ): void {
    if (registrations.some(({ regId, live }) => !live && this.#registrations.holds(regId))) {
      throw new Exit({ kind: 'broken', broken: { kind: 'registration_lost' } });
    }
    for (const { attempt, status } of attempts) {
      switch (status.kind) {
        case 'running':
          break;
        case 'cancel_requested': {
          const why: Cancelled = { kind: 'requested', reason: status.reason };
          this.#attempts.stop(attempt, why);
          break;
        }
        case 'gone':
          this.#attempts.gone(attempt);
          break;
      }
    }
  }
}
