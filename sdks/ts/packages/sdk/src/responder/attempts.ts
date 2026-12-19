import { attemptKey, compareAttempts, type AttemptRef } from './attempt-ref.js';
import { CtxImpl, ProgressSlot, Stop, type Cancelled, type Progress } from './ctx.js';
import type { Invoked } from './frames.js';
import type { Handler } from './handlers.js';
import type { Log } from './log.js';
import { Notify } from './notify.js';
import { reportedOf, type Failed, type Reported } from './reported.js';
import type { Handled, Start } from './serving.js';
import { Port, type Outbound } from './stream.js';
import type { StreamKind } from './stream-start.js';
import { handling, type Handling } from './trace.js';
import { waits, type Time } from '../time.js';

/** The shortest time between two progress reports of one attempt. */
const PROGRESS_GAP_MS = 1_000;
/** The shortest a result the node asked for again waits. */
const RESEND_FLOOR_MS = 100;
const DEFAULT_RESEND_CAP_MS = 10_000;

/** The attempt is one the responder already holds. */
export class AttemptsError extends Error {
  override readonly name = 'AttemptsError';
}

/** What a node answered a result with. */
export interface Ack {
  readonly accepted: boolean;
  readonly retry: boolean;
}

/** What an acknowledgement did to the attempt it was about. */
export type Acknowledged = 'accepted' | 'refused' | 'send_again' | 'unknown';

type Delivery =
  /** To be sent at the next opportunity. */
  | { readonly kind: 'due' }
  /** Sent, and not acknowledged yet. */
  | { readonly kind: 'awaiting' }
  /** The node asked for it again: it is sent again when its backoff ends, which the heartbeat does not shorten. */
  | { readonly kind: 'retry'; readonly dueMs: number };

type State =
  | { readonly kind: 'running' }
  /**
   * The handler returned its cancellation after a deadline only this runtime noticed. The node has not asked the
   * attempt to stop, so an ack would end the call as an unrequested cancel: the attempt stays in flight, its lease
   * kept alive by the heartbeats, until the node asks it to stop or says it is gone.
   */
  | { readonly kind: 'held' }
  | { readonly kind: 'reported'; readonly reported: Reported; delivery: Delivery };

interface Entry {
  readonly stop: Stop;
  readonly progress: ProgressSlot;
  lastProgressSentMs: number | undefined;
  state: State;
  /** Whether the node asked the attempt to stop, which the handler's stop reason may not say when this runtime's deadline came first. */
  cancelAsked: boolean;
  /** The channels of a streaming attempt. */
  port: Port | undefined;
  /** How many times the node asked for the result again since it was first sent, or since the Session began. */
  resends: number;
}

function streamKindOf(shape: Handler['shape']): StreamKind | undefined {
  return shape === 'unary' || shape === 'broadcast' ? undefined : shape;
}

/** How long a result the node has asked for again `resends` times waits to be sent again, never longer than `capMs`. */
function resendBackoff(resends: number, capMs: number): number {
  return Math.min(RESEND_FLOOR_MS * 2 ** Math.min(resends, 20), capMs);
}

/**
 * The attempts a responder is running or still owes the node a result for: their handlers, the signals that stop
 * them, the results waiting to be delivered and the progress waiting to be sent. An attempt stays here until the node
 * says it is over, which is later than the handler returning: the node keeps its lease alive through the heartbeats
 * that list it, and an attempt whose result nobody accepted is delivered again.
 */
export class Attempts {
  readonly #running = new Map<string, { attempt: AttemptRef; entry: Entry }>();
  readonly #time: Time;
  readonly #log: Log;
  /** What wakes the session when an attempt has progress or stream frames to send. */
  readonly progressWake = new Notify();
  /** What wakes the session when a handler finished. */
  readonly finishedWake = new Notify();
  #resendCapMs = DEFAULT_RESEND_CAP_MS;

  constructor(time: Time, log: Log) {
    this.#time = time;
    this.#log = log;
  }

  isEmpty(): boolean {
    return this.#running.size === 0;
  }

  #entry(state: State): Entry {
    return {
      stop: new Stop(),
      progress: new ProgressSlot(() => {
        this.progressWake.notify();
      }),
      lastProgressSentMs: undefined,
      state,
      cancelAsked: false,
      port: undefined,
      resends: 0,
    };
  }

  /** Starts the handler of an invocation, unless the responder already holds that attempt, running or not yet acknowledged. */
  start(invoked: Invoked, handler: Handler): void {
    const { details, stream } = invoked;
    const { attempt } = details;
    const key = attemptKey(attempt);
    if (this.#running.has(key)) {
      throw new AttemptsError(
        `the attempt ${attempt.callId}/${attempt.branch}/${String(attempt.attempt)} is already running`,
      );
    }
    if (stream?.kind !== streamKindOf(handler.shape)) {
      this.reportUnrunnable(attempt, 'wrong_pattern');
      return;
    }
    const entry = this.#entry({ kind: 'running' });
    let start: Start;
    if (stream === undefined) {
      start = { kind: 'unary', payload: invoked.payload };
    } else {
      const carried = stream.kind !== 'requestStream' && stream.firstItemCarried;
      const port = new Port(
        stream,
        carried ? invoked.payload : undefined,
        entry.stop,
        () => {
          this.progressWake.notify();
        },
        this.#log,
      );
      entry.port = port;
      start = {
        kind: 'stream',
        request: stream.kind === 'requestStream' ? invoked.payload : new Uint8Array(),
        incoming: port.incoming,
        sender: port.sender,
      };
    }
    const ctx = new CtxImpl(details, entry.stop, entry.progress, this.#log);
    this.#running.set(key, { attempt, entry });
    const running = handling(invoked.op, attempt.callId, details.trace, this.#log);
    void this.#run(
      key,
      entry,
      running,
      () => running.run(() => handler.run(ctx, start)),
      invoked.timeLeftMs,
    );
  }

  /**
   * Runs the handler, and tells it its deadline passed when the time its node said the attempt had left has passed.
   * Without a time left the handler is left to the node's stop notice. A handler is never stopped by force for its
   * deadline: the node ends the call, and the handler decides how to wind down.
   */
  async #run(
    key: string,
    entry: Entry,
    span: Handling,
    begin: () => Promise<Handled>,
    leftMs: number | undefined,
  ): Promise<void> {
    let outcome: { readonly handled: Handled } | { readonly failed: unknown };
    try {
      const running = begin();
      outcome = { handled: await this.#untilDeadline(entry, running, leftMs) };
    } catch (error) {
      outcome = { failed: error };
    }
    span.finish(failureOf(outcome));
    this.#finished(key, entry, outcome);
  }

  async #untilDeadline(
    entry: Entry,
    running: Promise<Handled>,
    leftMs: number | undefined,
  ): Promise<Handled> {
    if (leftMs === undefined) {
      return running;
    }
    if (leftMs <= 0) {
      entry.stop.stop({ kind: 'deadline_passed' });
      return running;
    }
    const timer = new AbortController();
    const deadline = this.#time
      .sleep(waits.handlerDeadline, leftMs, timer.signal)
      .then(() => 'deadline' as const)
      .catch(() => 'abandoned' as const);
    const first = await Promise.race([running.then(() => 'handled' as const), deadline]);
    timer.abort();
    if (first === 'deadline') {
      entry.stop.stop({ kind: 'deadline_passed' });
    }
    return running;
  }

  #finished(
    key: string,
    entry: Entry,
    outcome: { readonly handled: Handled } | { readonly failed: unknown },
  ): void {
    this.finishedWake.notify();
    const current = this.#running.get(key);
    let reported: Reported;
    if ('handled' in outcome) {
      const { handled } = outcome;
      if (handled.kind === 'undeclared') {
        this.#log.write(
          'error',
          `a handler failed with an error the op does not declare: ${handled.description}`,
        );
      }
      reported = reportedOf(handled);
    } else {
      this.#log.write('error', `a handler panicked: ${String(outcome.failed)}`);
      reported = { kind: 'failed', failed: 'panicked' };
    }
    if (current?.entry !== entry || entry.state.kind !== 'running') {
      return;
    }
    if (
      reported.kind === 'cancelled' &&
      !entry.cancelAsked &&
      entry.stop.why?.kind === 'deadline_passed'
    ) {
      entry.state = { kind: 'held' };
      return;
    }
    entry.state = { kind: 'reported', reported, delivery: { kind: 'due' } };
  }

  /** The channels of an attempt, or none, with a log, for an attempt nobody runs or one that has no stream. */
  #portOf(attempt: AttemptRef): Port | undefined {
    const port = this.#running.get(attemptKey(attempt))?.entry.port;
    if (port === undefined) {
      this.#log.write(
        'debug',
        `a frame of a stream came for an attempt that has no stream: ${attempt.callId}`,
      );
    }
    return port;
  }

  /** An item the caller sent for an attempt. */
  streamItem(attempt: AttemptRef, seq: number, payload: Uint8Array): void {
    this.#portOf(attempt)?.item(seq, payload);
  }

  /** What the caller granted for the items of an attempt. */
  streamCredits(attempt: AttemptRef, items: number, bytes: number): void {
    this.#portOf(attempt)?.credits(items, bytes);
  }

  /** The caller of an attempt sent nothing more. */
  streamHalfClose(attempt: AttemptRef, seq: number): void {
    this.#portOf(attempt)?.halfClose(seq);
  }

  #ports(): { attempt: AttemptRef; port: Port }[] {
    return [...this.#running.values()]
      .flatMap(({ attempt, entry }) =>
        entry.port === undefined ? [] : [{ attempt, port: entry.port }],
      )
      .sort((left, right) => compareAttempts(left.attempt, right.attempt));
  }

  /** At most `room` stream frames the attempts owe the node, each attempt's in the order they are due. */
  takeStreamFrames(room: number): { attempt: AttemptRef; frame: Outbound }[] {
    const due: { attempt: AttemptRef; frame: Outbound }[] = [];
    for (const { attempt, port } of this.#ports()) {
      const left = room - due.length;
      if (left <= 0) {
        break;
      }
      due.push(...port.takeOutbound(left).map((frame) => ({ attempt, frame })));
    }
    return due;
  }

  /** Whether stream frames wait to be written. */
  hasStreamBacklog(): boolean {
    return this.#ports().some(({ port }) => port.hasOutbound());
  }

  /** The Session that carried the streams is lost: their handlers are stopped and their attempts forgotten, so that none is resumed or heard of again. */
  abortStreams(): void {
    for (const { attempt } of this.#ports()) {
      const key = attemptKey(attempt);
      this.#running.get(key)?.entry.stop.stop({ kind: 'session_lost' });
      this.#running.delete(key);
    }
  }

  /** Records an attempt no handler can run, as the failure it is, to be reported like any other result. */
  reportUnrunnable(attempt: AttemptRef, failed: Failed): void {
    const key = attemptKey(attempt);
    if (this.#running.has(key)) {
      throw new AttemptsError(
        `the attempt ${attempt.callId}/${attempt.branch}/${String(attempt.attempt)} is already running`,
      );
    }
    this.#running.set(key, {
      attempt,
      entry: this.#entry({
        kind: 'reported',
        reported: { kind: 'failed', failed },
        delivery: { kind: 'due' },
      }),
    });
  }

  /** The results to send now, each of which then waits for its acknowledgement. */
  dueResults(): { attempt: AttemptRef; reported: Reported }[] {
    const due: { attempt: AttemptRef; reported: Reported }[] = [];
    for (const { attempt, entry } of this.#running.values()) {
      if (entry.port?.hasOutbound() === true) {
        continue;
      }
      const { state } = entry;
      if (state.kind === 'reported' && state.delivery.kind === 'due') {
        state.delivery = { kind: 'awaiting' };
        due.push({ attempt, reported: state.reported });
      }
    }
    return due.sort((left, right) => compareAttempts(left.attempt, right.attempt));
  }

  acknowledged(attempt: AttemptRef, ack: Ack): Acknowledged {
    const key = attemptKey(attempt);
    const held = this.#running.get(key);
    const state = held?.entry.state;
    if (held === undefined || state?.kind !== 'reported') {
      return 'unknown';
    }
    const { entry } = held;
    if (!ack.accepted && ack.retry) {
      const waitMs = resendBackoff(entry.resends, this.#resendCapMs);
      state.delivery = { kind: 'retry', dueMs: this.#time.now() + waitMs };
      entry.resends += 1;
      return 'send_again';
    }
    this.#running.delete(key);
    return ack.accepted ? 'accepted' : 'refused';
  }

  /** Keeps the backoff of a result the node asks for again within `capMs`, which is the interval of the Session's heartbeat. */
  resendWithin(capMs: number): void {
    this.#resendCapMs = capMs;
  }

  /** When the earliest result the node asked for again is due. */
  nextRetryDue(): number | undefined {
    const due = [...this.#running.values()].flatMap(({ entry }) =>
      entry.state.kind === 'reported' && entry.state.delivery.kind === 'retry'
        ? [entry.state.delivery.dueMs]
        : [],
    );
    return due.length === 0 ? undefined : Math.min(...due);
  }

  /** Makes due the results the node asked for again whose backoff has passed at `nowMs`. */
  retryDue(nowMs: number): void {
    for (const { entry } of this.#running.values()) {
      if (
        entry.state.kind === 'reported' &&
        entry.state.delivery.kind === 'retry' &&
        entry.state.delivery.dueMs <= nowMs
      ) {
        entry.state.delivery = { kind: 'due' };
      }
    }
  }

  /** Makes due every result the node did not accept yet, for a node that never saw them. */
  resendAll(): void {
    for (const { entry } of this.#running.values()) {
      if (entry.state.kind === 'reported') {
        entry.state.delivery = { kind: 'due' };
        entry.resends = 0;
      }
    }
  }

  /**
   * Tells the handler of an attempt why it is being stopped. The first reason is the one it keeps, but a cancel the
   * node asked for is remembered whichever came first, and releases a cancellation the handler already returned and
   * the attempt held.
   */
  stop(attempt: AttemptRef, why: Cancelled): void {
    const entry = this.#running.get(attemptKey(attempt))?.entry;
    if (entry === undefined) {
      return;
    }
    if (why.kind === 'requested' || why.kind === 'stream_ended') {
      entry.cancelAsked = true;
      if (entry.state.kind === 'held') {
        entry.state = {
          kind: 'reported',
          reported: { kind: 'cancelled' },
          delivery: { kind: 'due' },
        };
      }
    }
    entry.stop.stop(why);
  }

  /** The node holds the attempt no more: its handler is told, its result is never sent and its credit is free at once. */
  gone(attempt: AttemptRef): void {
    const key = attemptKey(attempt);
    const entry = this.#running.get(key)?.entry;
    if (entry === undefined) {
      return;
    }
    this.#running.delete(key);
    entry.stop.stop({ kind: 'gone' });
  }

  /** The attempts the node should hear the responder still holds, in a stable order. */
  inFlight(): AttemptRef[] {
    return [...this.#running.values()].map(({ attempt }) => attempt).sort(compareAttempts);
  }

  /** The drain timeout passed for the attempts `owned` selects: every handler of theirs still running is stopped for good and its attempt reported as failed. */
  stopForDrain(owned: (attempt: AttemptRef) => boolean): void {
    for (const { attempt, entry } of this.#running.values()) {
      if ((entry.state.kind === 'running' || entry.state.kind === 'held') && owned(attempt)) {
        entry.stop.stop({ kind: 'drain_timeout' });
        entry.state = {
          kind: 'reported',
          reported: { kind: 'failed', failed: 'drain_timeout' },
          delivery: { kind: 'due' },
        };
      }
    }
  }

  /** The progress to send now: at most one report per attempt, and only when the attempt's last was sent a second ago. */
  dueProgress(nowMs: number): { attempt: AttemptRef; progress: Progress }[] {
    const due: { attempt: AttemptRef; progress: Progress }[] = [];
    for (const { attempt, entry } of this.#running.values()) {
      const allowed =
        entry.lastProgressSentMs === undefined ||
        nowMs - entry.lastProgressSentMs >= PROGRESS_GAP_MS;
      if (entry.state.kind === 'running' && allowed) {
        const progress = entry.progress.take();
        if (progress !== undefined) {
          entry.lastProgressSentMs = nowMs;
          due.push({ attempt, progress });
        }
      }
    }
    return due.sort((left, right) => compareAttempts(left.attempt, right.attempt));
  }

  /** When the earliest report that is waiting may be sent. */
  nextProgressDue(nowMs: number): number | undefined {
    const due = [...this.#running.values()].flatMap(({ entry }) =>
      entry.state.kind === 'running' && entry.progress.isWaiting()
        ? [
            entry.lastProgressSentMs === undefined
              ? nowMs
              : entry.lastProgressSentMs + PROGRESS_GAP_MS,
          ]
        : [],
    );
    return due.length === 0 ? undefined : Math.min(...due);
  }
}

/** Why the span of a handler is an error, if it is one: a handler that answered with a response is not. */
function failureOf(
  outcome: { readonly handled: Handled } | { readonly failed: unknown },
): string | undefined {
  if (!('handled' in outcome)) {
    return 'the handler did not finish';
  }
  switch (outcome.handled.kind) {
    case 'response':
      return undefined;
    case 'declared':
      return 'the handler answered with a declared error';
    case 'undeclared':
      return 'the handler failed with an error the op does not declare';
    case 'cancelled':
      return 'the handler stopped because its call was cancelled';
  }
}
