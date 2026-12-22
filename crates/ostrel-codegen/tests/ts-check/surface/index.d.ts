import type { Message } from "@bufbuild/protobuf";
import type { GenMessage } from "@bufbuild/protobuf/codegenv2";

export interface ProgressReport {
  readonly percent: number | undefined;
  readonly message: string;
}
export interface CallOptions {
  readonly onBehalfOf?: string;
  readonly timeoutMs?: number;
  readonly metadata?: Readonly<Record<string, string>>;
  readonly targetGroup?: string;
  readonly idempotencyKey?: string;
  readonly onProgress?: (report: ProgressReport) => void;
  readonly throwOnError?: boolean;
}

export type AdmittedRanges = "^0.2.0";
export type RuntimeAdmits<R extends string> = R extends AdmittedRanges ? true : never;
export declare function requireRuntime(range: string): void;
export declare function bytesFromBase64(text: string): Uint8Array;

export interface DeclaredErrors<E> {
  decode(typeName: string, payload: Uint8Array): E | undefined;
  encode(error: E): { readonly typeName: string; readonly payload: Uint8Array };
}
export interface KeyField<Req> {
  readonly path: string;
  readonly isEmpty: (request: Req) => boolean;
}
export interface OpSpec<Req extends Message, Res extends Message, E> {
  readonly id: string;
  readonly contentHash: string;
  readonly requestType: string;
  readonly request: GenMessage<Req>;
  readonly response: GenMessage<Res>;
  readonly errors: DeclaredErrors<E>;
  readonly atLeastOnce?: boolean;
  readonly keying?: "request" | "header" | "generated";
  readonly keyField?: KeyField<Req>;
  readonly targetsGroup?: boolean;
  readonly deprecated?: boolean;
}
export type OpShape = "unary" | "broadcast" | "requestStream" | "streamRequest" | "channel";
export interface Op<Req extends Message, Res extends Message, E, S extends OpShape> {
  readonly spec: OpSpec<Req, Res, E>;
  readonly shape: S;
}
export declare function unaryOp<Req extends Message, Res extends Message, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "unary">;
export declare function broadcastOp<Req extends Message, Res extends Message, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "broadcast">;
export declare function requestStreamOp<Req extends Message, Res extends Message, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "requestStream">;
export declare function streamRequestOp<Req extends Message, Res extends Message, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "streamRequest">;
export declare function channelOp<Req extends Message, Res extends Message, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "channel">;

export type Executed = "yes" | "no" | "unknown";
export interface DeclaredFailure<E> {
  readonly kind: "declared";
  readonly error: E;
  readonly message: string | undefined;
  readonly retryable: boolean;
  readonly executed: Executed;
}
export interface OstrelFailure {
  readonly kind: "ostrel";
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
}
export type CallFailure<E> = DeclaredFailure<E> | OstrelFailure;
export type Result<T, E> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly failure: CallFailure<E> };
/**
 * `Yes` where `throwOnError` is the literal `true`, `No` where it is the literal `false` or absent, and either where it
 * is only known to be a `boolean`, since the runtime then may throw. Options held in a variable must keep the literal
 * (`as const`, or typed `{ readonly throwOnError: true }`).
 */
export type WhenThrowing<O extends CallOptions, Yes, No> = O extends { readonly throwOnError: true }
  ? Yes
  : O extends { readonly throwOnError: false }
    ? No
    : O extends { readonly throwOnError: boolean }
      ? Yes | No
      : No;
export type Outcome<R, E, O extends CallOptions> = WhenThrowing<O, R, Result<R, E>>;

export interface CallSnapshot { readonly state: string }
export interface CallHandle<R, E, O extends CallOptions> {
  readonly callId: string;
  result(): Promise<Outcome<R, E, O>>;
  cancel(reason?: string): Promise<CallSnapshot>;
  detach(): Promise<void>;
}
export type Attachment<R, E, O extends CallOptions> =
  | { readonly running: true; readonly handle: CallHandle<R, E, O> }
  | { readonly running: false; readonly outcome: Outcome<R, E, O> };
export type StartOutcome<R, E, O extends CallOptions> = WhenThrowing<O, CallHandle<R, E, O>, Result<CallHandle<R, E, O>, E>>;
export type AttachOutcome<R, E, O extends CallOptions> = WhenThrowing<O, Attachment<R, E, O>, Result<Attachment<R, E, O>, E>>;

export type BranchResult<R, E> =
  | { readonly responder: string; readonly ok: true; readonly value: R }
  | { readonly responder: string; readonly ok: false; readonly failure: CallFailure<E> };
export interface Branches<R, E> extends AsyncIterable<BranchResult<R, E>> {
  readonly callId: string;
}
export interface Collected<R, E> {
  readonly callId: string;
  readonly branches: readonly BranchResult<R, E>[];
  readonly decided: boolean;
}
export interface ServerStream<R, E> extends AsyncIterable<R> {
  readonly callId: string;
  cancel(reason?: string): Promise<void>;
  result(): Promise<Result<void, E>>;
}
export interface ClientStream<I, R, E> {
  readonly callId: string;
  send(item: I): Promise<void>;
  close(): Promise<void>;
  cancel(reason?: string): Promise<void>;
  result(): Promise<Result<R, E>>;
}
export interface BidiStream<I, R, E> extends AsyncIterable<R> {
  readonly callId: string;
  send(item: I): Promise<void>;
  close(): Promise<void>;
  cancel(reason?: string): Promise<void>;
  result(): Promise<Result<void, E>>;
}

export declare class Ostrel {
  call<Req extends Message, Res extends Message, E, O extends CallOptions = CallOptions>(op: Op<Req, Res, E, "unary">, request: Req, options?: O): Promise<Outcome<Res, E, O>>;
  start<Req extends Message, Res extends Message, E, O extends CallOptions = CallOptions>(op: Op<Req, Res, E, "unary">, request: Req, options?: O): Promise<StartOutcome<Res, E, O>>;
  attach<Req extends Message, Res extends Message, E, O extends CallOptions = CallOptions>(op: Op<Req, Res, E, "unary">, callId: string, options?: O): Promise<AttachOutcome<Res, E, O>>;
  branches<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "broadcast">, request: Req, options?: CallOptions): Promise<Branches<Res, E>>;
  collect<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "broadcast">, request: Req, options?: CallOptions): Promise<Collected<Res, E>>;
  requestStream<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "requestStream">, request: Req, options?: CallOptions): ServerStream<Res, E>;
  streamRequest<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "streamRequest">, options?: CallOptions, first?: Req): ClientStream<Req, Res, E>;
  channel<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "channel">, options?: CallOptions, first?: Req): BidiStream<Req, Res, E>;
}

export interface Ctx {
  readonly callId: string;
}
export interface Incoming<T> extends AsyncIterable<T> {}
export interface Sender<T> {
  send(item: T): Promise<void>;
}
export interface Declared<E> {
  readonly declared: E;
  readonly message: string | undefined;
  readonly retryable: boolean;
}
export declare function declared<E>(error: E, options?: { readonly message?: string; readonly retryable?: boolean }): Declared<E>;

declare const handlersBrand: unique symbol;
export interface Handlers {
  readonly [handlersBrand]: true;
}
declare const entryBrand: unique symbol;
export interface HandlerEntry<S extends OpShape> {
  readonly [entryBrand]: S;
}
export declare function handlers(contentHash: string, descriptorSet: Uint8Array, entries: readonly HandlerEntry<OpShape>[]): Handlers;
export declare function unaryHandler<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "unary" | "broadcast">, run: (ctx: Ctx, request: Req) => Promise<Res | Declared<E>>): HandlerEntry<"unary">;
export declare function requestStreamHandler<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "requestStream">, run: (ctx: Ctx, request: Req, out: Sender<Res>) => Promise<void | Declared<E>>): HandlerEntry<"requestStream">;
export declare function streamRequestHandler<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "streamRequest">, run: (ctx: Ctx, items: Incoming<Req>) => Promise<Res | Declared<E>>): HandlerEntry<"streamRequest">;
export declare function channelHandler<Req extends Message, Res extends Message, E>(op: Op<Req, Res, E, "channel">, run: (ctx: Ctx, items: Incoming<Req>, out: Sender<Res>) => Promise<void | Declared<E>>): HandlerEntry<"channel">;
