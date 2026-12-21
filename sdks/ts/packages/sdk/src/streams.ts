import type { CallSnapshot } from './snapshot.js';
import type { CallFailure, Result } from './result.js';

/** How one branch of a broadcast ended; `responder` names the group of Responders that served it. */
export type BranchResult<R, E> =
  | { readonly responder: string; readonly ok: true; readonly value: R }
  | { readonly responder: string; readonly ok: false; readonly failure: CallFailure<E> };

/**
 * The branches of a broadcast as they end. Stopping the iteration early leaves the call followed: {@link Branches.collect}
 * goes on to the decision, and {@link Branches.detach} stops waiting for it.
 */
export interface Branches<R, E> extends AsyncIterable<BranchResult<R, E>> {
  readonly callId: string;
  /** How the call ended with every branch of it, waiting for the decision if the branches were not read to the end. */
  collect(): Promise<Collected<R, E>>;
  /** Asks Ostrel to stop the call, for every party waiting on it. */
  cancel(reason?: string): Promise<CallSnapshot>;
  /** Tells the gateway this caller stops waiting, which leaves the call running. */
  detach(): Promise<void>;
}

/** A broadcast and every branch of it. */
export interface Collected<R, E> {
  /** The id of the call Ostrel accepted, or nothing where it was never accepted. */
  readonly callId: string | undefined;
  /** Every branch the decision lists, in the order of the dispatch; those received where the call was not decided. */
  readonly branches: readonly BranchResult<R, E>[];
  /** Whether Ostrel decided the call, as against the sdk ending it because the call could not be followed any further. */
  readonly decided: boolean;
  /** How the call as a whole ended: the response the collect rule chose, or why there is none. */
  readonly outcome: Result<R, E>;
}

/** A broadcast that was attached to: its branches as they end, or how it ended where it had ended already. */
export type BroadcastAttachment<R, E> =
  | { readonly running: true; readonly branches: Branches<R, E> }
  | { readonly running: false; readonly collected: Collected<R, E> };

/** The items a responder sends for one request. */
export interface ServerStream<R, E> extends AsyncIterable<R> {
  /** The id of the call Ostrel accepted, or nothing where it was never accepted: `result` says why. */
  callId(): Promise<string | undefined>;
  cancel(reason?: string): Promise<CallSnapshot | undefined>;
  /** How the call ended, once the items not yet taken are taken and dropped. */
  result(): Promise<Result<void, E>>;
}

/** The items a caller sends for one response. */
export interface ClientStream<I, R, E> {
  callId(): Promise<string | undefined>;
  send(item: I): Promise<void>;
  close(): Promise<void>;
  /** Gives the sending half up before it was closed, as a Rust sender dropped unclosed does: the call is cancelled. Nothing where it was closed or the call ended. */
  abandonSender(): Promise<void>;
  cancel(reason?: string): Promise<CallSnapshot | undefined>;
  result(): Promise<Result<R, E>>;
}

/** Items in both directions. */
export interface BidiStream<I, R, E> extends AsyncIterable<R> {
  callId(): Promise<string | undefined>;
  send(item: I): Promise<void>;
  close(): Promise<void>;
  /** Gives the sending half up before it was closed, as a Rust sender dropped unclosed does: the call is cancelled. Nothing where it was closed or the call ended. */
  abandonSender(): Promise<void>;
  cancel(reason?: string): Promise<CallSnapshot | undefined>;
  /** How the call ended, once the items not yet taken are taken and dropped. */
  result(): Promise<Result<void, E>>;
}

type SendErrorKind = 'larger_than_the_window' | 'ended' | 'closed';

/** Why an item was not sent. */
export class StreamSendError extends Error {
  override readonly name = 'StreamSendError';

  private constructor(
    readonly kind: SendErrorKind,
    message: string,
  ) {
    super(message);
  }

  static largerThanTheWindow(length: number, window: number): StreamSendError {
    return new StreamSendError(
      'larger_than_the_window',
      `an item of ${String(length)} bytes is larger than the window of ${String(window)} bytes, so no grant can cover it`,
    );
  }

  static ended(): StreamSendError {
    return new StreamSendError('ended', 'the call has ended');
  }

  static closed(): StreamSendError {
    return new StreamSendError('closed', 'the sender was closed');
  }
}
