import type { Executed } from './codes.js';

/** How a call ended without a response, or without the error its op declares. */
export interface OstrelFailure {
  readonly kind: 'ostrel';
  /** The outcome code the gateway or the runtime ended the call with: `REJECTED`, `RESPONDER_FAILED`, `INTERNAL`... */
  readonly code: string;
  readonly executed: Executed;
  /** Set when `code` is `REJECTED`: `INVALID_ARGUMENT`, `UNAUTHENTICATED`... */
  readonly rejectReason: string | undefined;
  readonly detail: string | undefined;
  /** A machine-readable refinement of the failure, such as `FIELD_TOO_LARGE`. */
  readonly detailCode: string | undefined;
  readonly attempts: number;
  readonly retryAfterMs: number | undefined;
  /** The quota a `THROTTLED` call hit, when the gateway named it. */
  readonly quotaLimit: QuotaLimit | undefined;
  /** What the sdk stood in for Ostrel with; nothing where a final frame of the gateway decided the call. */
  readonly interruption: InterruptionInfo | undefined;
}

/** The kind of an interruption and of its cause, as Rust's `Failure::interruption` names them. */
export interface InterruptionInfo {
  readonly kind: string;
  /** Set for a break of the stream and for a protocol violation; `code` only for a break the gateway ended with one. */
  readonly cause: { readonly kind: string; readonly code: string | undefined } | undefined;
}

export interface QuotaLimit {
  readonly quota: string;
  readonly limit: number;
  readonly windowMs: number | undefined;
}

export interface DeclaredFailure<E> {
  readonly kind: 'declared';
  readonly error: E;
  readonly message: string | undefined;
  readonly retryable: boolean;
  readonly executed: Executed;
}

export type CallFailure<E> = DeclaredFailure<E> | OstrelFailure;

export type Result<T, E> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly failure: CallFailure<E> };
