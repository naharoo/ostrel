import { inspect } from 'node:util';

import type { OutcomeCode } from '../codes.js';
import type { AttemptRef } from './attempt-ref.js';
import type { Attributes } from './attributes.js';
import { CancelledError } from './cancelled-error.js';
import type { Log } from './log.js';

/** The longest progress message, in characters. */
export const MAX_PROGRESS_MESSAGE_CHARACTERS = 256;
const MAX_PERCENT = 100;

/** Why an attempt is being stopped, which a handler that stops cooperates with. */
export type Cancelled =
  /** The call was cancelled, or the node stopped the attempt for another reason it names. */
  | { readonly kind: 'requested'; readonly reason: string }
  | { readonly kind: 'deadline_passed' }
  /** The node no longer holds the attempt: its result was accepted or another attempt won, its lease expired, or the call is over. */
  | { readonly kind: 'gone' }
  /** The responder is shutting down and waited as long as it was told to. */
  | { readonly kind: 'drain_timeout' }
  /** The node ended the stream of the call, which no cancel it sent says. */
  | { readonly kind: 'stream_ended'; readonly code: OutcomeCode; readonly detailCode: string }
  /** The Session that carried the stream was lost. A stream is never resumed. */
  | { readonly kind: 'session_lost' };

export function describeCancelled(why: Cancelled): string {
  switch (why.kind) {
    case 'requested':
      return why.reason === '' ? 'the call was cancelled' : `the call was cancelled: ${why.reason}`;
    case 'deadline_passed':
      return "the attempt's deadline passed";
    case 'gone':
      return 'the attempt has ended on the node';
    case 'drain_timeout':
      return "the responder's drain timeout passed";
    case 'stream_ended':
      return why.detailCode === ''
        ? `the node ended the stream: ${why.code}`
        : `the node ended the stream: ${why.code} (${why.detailCode})`;
    case 'session_lost':
      return 'the session that carried the stream was lost';
  }
}

/** A client or an end user, as the node identified it. */
export class Identity {
  readonly id: string;
  readonly labels: ReadonlyMap<string, string>;
  readonly attributes: Attributes | undefined;

  constructor(id: string, labels: ReadonlyMap<string, string>, attributes: Attributes | undefined) {
    this.id = id;
    this.labels = labels;
    this.attributes = attributes;
  }
}

const REDACTED = 'ForwardedToken(<redacted>)';

/** The token of the end user a call is made for, which an op that forwards it passes on. Never printed. */
export class ForwardedToken {
  readonly #token: string;

  constructor(token: string) {
    this.#token = token;
  }

  expose(): string {
    return this.#token;
  }

  toString(): string {
    return REDACTED;
  }

  toJSON(): string {
    return REDACTED;
  }

  [inspect.custom](): string {
    return REDACTED;
  }
}

/** The W3C trace context of an invocation, as the node sent it. */
export interface TraceContext {
  readonly traceparent: string;
  readonly tracestate: string;
  readonly baggage: string;
}

/** Everything the invocation told the runtime about the call, besides the request. */
export interface CallDetails {
  readonly attempt: AttemptRef;
  readonly deadlineMs: number;
  readonly attemptDeadlineMs: number | undefined;
  readonly declaredErrors: readonly string[];
  readonly requestType: string;
  readonly responseType: string;
  readonly idempotencyKey: string | undefined;
  readonly metadata: ReadonlyMap<string, string>;
  readonly client: Identity;
  readonly user: Identity | undefined;
  readonly tenant: string;
  readonly forwardedToken: ForwardedToken | undefined;
  readonly trace: TraceContext | undefined;
}

/** What a handler is told about the invocation it serves, and the one thing it tells back while it runs. */
export interface Ctx {
  readonly callId: string;
  readonly attempt: number;
  readonly idempotencyKey: string | undefined;
  /** When the call ends whatever happens, or when the attempt does if that is sooner. */
  readonly deadline: Date;
  /** When this attempt ends if the op's attempt timeout is what ends it; none where the op has no attempt timeout. */
  readonly attemptDeadline: Date | undefined;
  /** The fully-qualified protobuf names of the errors the op declares. */
  readonly declaredErrors: readonly string[];
  readonly requestType: string;
  readonly responseType: string;
  readonly client: Identity;
  /** The end user the call is made for, if it is made for one. */
  readonly user: Identity | undefined;
  /** The tenant the call belongs to; empty when it belongs to none. */
  readonly tenant: string;
  readonly metadata: ReadonlyMap<string, string>;
  readonly forwardedToken: ForwardedToken | undefined;
  /** The trace context of the attempt, as the node sent it. */
  readonly trace: TraceContext | undefined;
  /** Aborts when the attempt is stopped. */
  readonly signal: AbortSignal;
  readonly isCancelled: boolean;
  /** Why the attempt is being stopped, once it is. */
  readonly cancellation: Cancelled | undefined;
  /** Waits until the attempt is stopped, whether by a cancel, by its deadline, because the node no longer holds it or because the responder is shutting down. */
  cancelled(): Promise<Cancelled>;
  /**
   * The error a handler throws to report that it stopped because the call was cancelled. It is sent as it is, also when
   * nothing cancelled the attempt: the node decides what a cancellation nobody asked for ends the call with.
   */
  cancelledError(): Error;
  /**
   * Tells the node how far the handler is. The report is sent at once, and at most once a second per attempt: reports
   * in between are replaced by the latest. A report the node would refuse, a percentage over 100 or a message longer
   * than 256 characters, is dropped, and the first of an invocation is logged.
   */
  progress(percent: number | undefined, message: string): void;
}

/** The first reason an attempt was stopped for, which whoever waits for it is told. */
export class Stop {
  #why: Cancelled | undefined;
  readonly #controller = new AbortController();
  #listeners: ((why: Cancelled) => void)[] = [];

  get why(): Cancelled | undefined {
    return this.#why;
  }

  get signal(): AbortSignal {
    return this.#controller.signal;
  }

  /** Stops the attempt for `why` unless it was stopped already, which then keeps its reason. */
  stop(why: Cancelled): void {
    if (this.#why !== undefined) {
      return;
    }
    this.#why = why;
    this.#controller.abort(new CancelledError(describeCancelled(why)));
    const listeners = this.#listeners;
    this.#listeners = [];
    for (const listener of listeners) {
      listener(why);
    }
  }

  /** Calls `listener` with the reason, once, when the attempt is stopped, or at once where it was. */
  onStop(listener: (why: Cancelled) => void): void {
    if (this.#why === undefined) {
      this.#listeners.push(listener);
    } else {
      listener(this.#why);
    }
  }

  whenStopped(): Promise<Cancelled> {
    return new Promise((resolve) => {
      this.onStop(resolve);
    });
  }
}

/** What a handler reported about how far it is. */
export interface Progress {
  readonly percent: number | undefined;
  readonly message: string;
}

/** The latest progress of one attempt that was not sent yet, and the wake that tells the session so. */
export class ProgressSlot {
  #latest: Progress | undefined;
  readonly #wake: () => void;
  refusalLogged = false;

  constructor(wake: () => void) {
    this.#wake = wake;
  }

  record(progress: Progress): void {
    this.#latest = progress;
    this.#wake();
  }

  take(): Progress | undefined {
    const latest = this.#latest;
    this.#latest = undefined;
    return latest;
  }

  isWaiting(): boolean {
    return this.#latest !== undefined;
  }
}

function refusal(percent: number | undefined, message: string): string | undefined {
  if (percent !== undefined) {
    if (percent > MAX_PERCENT) {
      return `a progress of ${String(percent)} percent is more than ${String(MAX_PERCENT)}`;
    }
    if (!Number.isInteger(percent) || percent < 0) {
      return `a progress of ${String(percent)} percent is no whole number of percent from 0 to ${String(MAX_PERCENT)}`;
    }
  }
  const characters = Array.from(message).length;
  return characters > MAX_PROGRESS_MESSAGE_CHARACTERS
    ? `a progress message of ${String(characters)} characters is longer than the ${String(MAX_PROGRESS_MESSAGE_CHARACTERS)} allowed`
    : undefined;
}

/** What a handler is told about the invocation it serves. The runtime builds one from each invocation. */
export class CtxImpl implements Ctx {
  readonly #details: CallDetails;
  readonly #stop: Stop;
  readonly #progress: ProgressSlot;
  readonly #log: Log;

  constructor(details: CallDetails, stop: Stop, progress: ProgressSlot, log: Log) {
    this.#details = details;
    this.#stop = stop;
    this.#progress = progress;
    this.#log = log;
  }

  get callId(): string {
    return this.#details.attempt.callId;
  }

  get attempt(): number {
    return this.#details.attempt.attempt;
  }

  get idempotencyKey(): string | undefined {
    return this.#details.idempotencyKey;
  }

  get deadline(): Date {
    return new Date(this.#details.deadlineMs);
  }

  get attemptDeadline(): Date | undefined {
    const { attemptDeadlineMs } = this.#details;
    return attemptDeadlineMs === undefined ? undefined : new Date(attemptDeadlineMs);
  }

  get declaredErrors(): readonly string[] {
    return this.#details.declaredErrors;
  }

  get requestType(): string {
    return this.#details.requestType;
  }

  get responseType(): string {
    return this.#details.responseType;
  }

  get client(): Identity {
    return this.#details.client;
  }

  get user(): Identity | undefined {
    return this.#details.user;
  }

  get tenant(): string {
    return this.#details.tenant;
  }

  get metadata(): ReadonlyMap<string, string> {
    return this.#details.metadata;
  }

  get forwardedToken(): ForwardedToken | undefined {
    return this.#details.forwardedToken;
  }

  get trace(): TraceContext | undefined {
    return this.#details.trace;
  }

  get signal(): AbortSignal {
    return this.#stop.signal;
  }

  get isCancelled(): boolean {
    return this.#stop.why !== undefined;
  }

  get cancellation(): Cancelled | undefined {
    return this.#stop.why;
  }

  cancelled(): Promise<Cancelled> {
    return this.#stop.whenStopped();
  }

  cancelledError(): Error {
    return new CancelledError('the handler stopped because its call was cancelled');
  }

  progress(percent: number | undefined, message: string): void {
    const refused = refusal(percent, message);
    if (refused !== undefined) {
      if (!this.#progress.refusalLogged) {
        this.#progress.refusalLogged = true;
        this.#log.write(
          'warn',
          `a progress report of the call ${this.callId} was dropped: ${refused}; the reports of this invocation that are refused later are dropped without a log`,
        );
      }
      return;
    }
    this.#progress.record({ percent, message });
  }
}
