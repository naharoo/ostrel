# 0955. A TypeScript stub is one module beside the first file of its contract, importing protobuf-es by namespace and calling the runtime through ops

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md) makes a foreign-language stub declarative. TypeScript needs its own place for the output, its own way to name `@bufbuild/protobuf` v2's output, and the surface of `@naharoo/ostrel-sdk` the stub calls, which `sdks/ts` (package 9e) implements. [ADR 0912](0912-the-typescript-caller-returns-the-declared-error-union-by-default-and-throws-only-when-asked.md) makes the declared-error union the default result and throwing opt-in.

## Decision

**Place and names.** One module per contract, `<directory of the contract's first file>/<its stem>_ostrel.ts` (`acme/orders/v1/orders_ostrel.ts`); the first file is the first by name among the files of the contract's package. Each message module the stub needs is imported by namespace, `import * as pb0 from "./orders_pb.js"`, in the order of the files' names, with the extension `ts_import_extension` gives and a path relative to the stub's directory; a stub imports `@bufbuild/protobuf` as `protobuf` only when an op declares an error, and the runtime as `sdk`. A message type is protobuf-es's name (`pb0.Quote_Line` for a nested message, its schema `pb0.Quote_LineSchema`). A service is a `const` object of op ids (`Orders.CREATE`), a class `OrdersClient`, an interface `OrdersHandler` with its function `ordersHandlers(handler)`, and per op a union `OrdersCreateError`, its codec `ordersCreateErrors` and the op `ordersCreateOp`. The module also exports `CONTENT_HASH`, `REQUIRED_RUNTIME` and `DESCRIPTOR_SET` (base64 in 96-character literals, decoded once by the runtime's `bytesFromBase64`).

**Results.** A client method has the options `CallOptions` and answers `sdk.Outcome<Res, Error, O>`, where the runtime's type is the response, or the union of the call's success and failure, according to whether `O` sets `throwOnError`; `startX` and `attachX` the same for the started and the attached call; a Broadcast op has `xBranches` and `xCollect`; the three streams have `x(options?, first?)` (`watch(request, options?)` for a request-stream) answering the runtime's stream types. A declared error is `{ readonly type: "InsufficientStock"; readonly error: pb0.InsufficientStock }`, the type being the message's name; the runtime adds the message, the retryability and `executed`. An op that declares none has the union `never`.

**Checks.** The stub calls `sdk.requireRuntime(REQUIRED_RUNTIME)` before it declares an op and assigns `true` to `sdk.RuntimeAdmits<typeof REQUIRED_RUNTIME>` ([ADR 0953](0953-a-stub-generated-for-another-runtime-fails-at-the-first-point-its-language-binds-it-to-the-runtime.md)). The key field's emptiness test is `isEmpty(request)`, which the runtime calls before it sends.

**The surface** the stub calls, which the TypeScript SDK declares. The generated module was type-checked under `tsc` 5.9.3 with `strict`, `exactOptionalPropertyTypes`, `noUncheckedIndexedAccess` and `verbatimModuleSyntax` against the real `@bufbuild/protobuf` 2.17.0 and the output of `protoc-gen-es` 2.12.0, and against a *declaration of this surface written for the check*, not against the SDK, which is not yet built: the surface is a contract the SDK implements, not a test of it. The declaration and the check are committed (`crates/ostrel-codegen/tests/ts-check/`, run by `check.sh`, which needs node, npm, protoc and a network, so it is not in `just ready`): `usage_check.ts` implements a real `OrdersHandler`, returns a response and an `sdk.declared(...)`, calls the client with and without `throwOnError`, and carries `@ts-expect-error` lines that fail the check if they stop being errors. Package 9e starts from this declaration and keeps the check green against its own build. A message schema is `GenMessage<T>` from `@bufbuild/protobuf/codegenv2` (`DescMessage` in general); protobuf-es v2 has no `Schema` type. `ordersCreateErrors` and `ordersCreateOp` are module-private in the stub; only the `OrdersCreateError` union is exported.

`RuntimeAdmits<R>` resolves to `true` when `R` is a caret range the SDK's own version satisfies and to `never` otherwise, so `const x: RuntimeAdmits<typeof REQUIRED_RUNTIME> = true` is a compile error for a stub generated for a runtime the SDK does not admit. `AdmittedRanges` is the SDK's list of the caret ranges it admits (here `"^0.1.0"`); a runtime that cannot compute it at build time declares `type RuntimeAdmits<R extends string> = true`, and the import-time `requireRuntime` check alone stands.

**Failures and the refusals of a call.** `OstrelFailure` mirrors `ostrel-sdk`'s `Failure`: `code` is the outcome code (`REJECTED`, `RESPONDER_FAILED`, `INTERNAL`...), never a reject reason; `rejectReason` is set when the code is `REJECTED`; `detailCode`, `attempts` and `retryAfterMs` are carried as the Rust failure carries `detail_code`, `attempts` and `retry_after`. The result types of the block (`Result`, `Outcome`, the handles and the streams) are 9e's to implement, mirroring `ostrel-sdk`; the stub reads none of their members. The runtime refuses a `targetGroup` on an op not marked `targetsGroup`, and refuses an idempotency key unless `keying` is `header` or `generated`; the refusal is outcome `REJECTED`, reason `INVALID_ARGUMENT`, `executed` `NO` (`OstrelFailure` with `code: "REJECTED"` and `rejectReason: "INVALID_ARGUMENT"`, or `OstrelCallError` when `throwOnError` is set). A key on an op keyed by the request is refused too: the node ignores a caller's out-of-band key there and it would vanish without a word.

**`throwOnError` and its type.** `Outcome` is the response where `throwOnError` is the literal `true`, the `Result` where it is the literal `false` or absent, and the union of both where it is only known to be a `boolean`, because the runtime then may throw. Options held in a variable keep the literal with `as const` (or a type `{ readonly throwOnError: true }`); a plain `const opts = { throwOnError: true }` widens to `boolean` and gives the union, which is honest and which the check pins. The runtime tells a `Declared<E>` a handler returns from a response by `$typeName`, which every protobuf-es message has and a `Declared` has not.

A handler answers a declared error of its op by returning `sdk.declared(error, { message, retryable })`; the runtime encodes it through the op's `DeclaredErrors`. A handler of an op that declares no error has `never` there.

```ts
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

export type AdmittedRanges = "^0.1.0";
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
```

## Consequences

The runtime's types decide what a caller sees; the stub adds only the contract's types. `RuntimeAdmits` is cheap to implement for a runtime whose version is a literal type and costs the SDK a build step that writes it. The stub is not formatted by prettier and is excluded from the SDK's lint, as generated code.
