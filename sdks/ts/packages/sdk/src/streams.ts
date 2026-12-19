import type { CallFailure, Result } from './result.js';

/** How one branch of a broadcast ended. */
export type BranchResult<R, E> =
  | { readonly responder: string; readonly ok: true; readonly value: R }
  | { readonly responder: string; readonly ok: false; readonly failure: CallFailure<E> };

/** The branches of a broadcast as they end. */
export interface Branches<R, E> extends AsyncIterable<BranchResult<R, E>> {
  readonly callId: string;
}

/** A broadcast and every branch of it. */
export interface Collected<R, E> {
  readonly callId: string;
  readonly branches: readonly BranchResult<R, E>[];
  readonly decided: boolean;
}

/** The items a responder sends for one request. */
export interface ServerStream<R, E> extends AsyncIterable<R> {
  readonly callId: string;
  cancel(reason?: string): Promise<void>;
  result(): Promise<Result<void, E>>;
}

/** The items a caller sends for one response. */
export interface ClientStream<I, R, E> {
  readonly callId: string;
  send(item: I): Promise<void>;
  close(): Promise<void>;
  cancel(reason?: string): Promise<void>;
  result(): Promise<Result<R, E>>;
}

/** Items in both directions. */
export interface BidiStream<I, R, E> extends AsyncIterable<R> {
  readonly callId: string;
  send(item: I): Promise<void>;
  close(): Promise<void>;
  cancel(reason?: string): Promise<void>;
  result(): Promise<Result<void, E>>;
}
