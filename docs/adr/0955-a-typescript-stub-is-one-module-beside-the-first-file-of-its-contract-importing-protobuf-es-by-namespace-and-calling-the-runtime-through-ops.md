# 0955. A TypeScript stub is one module beside the first file of its contract, importing protobuf-es by namespace and calling the runtime through ops

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0952](0952-a-stub-is-declarative-an-op-is-a-value-the-runtime-calls-and-serves-and-the-runtime-owes-the-stubs-a-small-fixed-surface.md) makes a foreign-language stub declarative. TypeScript needs its own place for the output, its own way to name `@bufbuild/protobuf` v2's output, and the surface of `@naharoo/ostrel-sdk` the stub calls, which `sdks/ts` (package 9e) implements. [ADR 0912](0912-the-typescript-caller-returns-the-declared-error-union-by-default-and-throws-only-when-asked.md) makes the declared-error union the default result and throwing opt-in.

## Decision

**Place and names.** One module per contract, `<directory of the contract's first file>/<its stem>_ostrel.ts` (`acme/orders/v1/orders_ostrel.ts`); the first file is the first by name among the files of the contract's package. Each message module the stub needs is imported by namespace, `import * as pb0 from "./orders_pb.js"`, in the order of the files' names, with the extension `ts_import_extension` gives and a path relative to the stub's directory; a stub imports `@bufbuild/protobuf` as `protobuf` only when an op declares an error, and the runtime as `sdk`. A message type is protobuf-es's name (`pb0.Quote_Line` for a nested message, its schema `pb0.Quote_LineSchema`). A service is a `const` object of op ids (`Orders.CREATE`), a class `OrdersClient`, an interface `OrdersHandler` with its function `ordersHandlers(handler)`, and per op a union `OrdersCreateError`, its codec `ordersCreateErrors` and the op `ordersCreateOp`. The module also exports `CONTENT_HASH`, `REQUIRED_RUNTIME` and `DESCRIPTOR_SET` (base64 in 96-character literals, decoded once by the runtime's `bytesFromBase64`).

**Results.** A client method has the options `CallOptions` and answers `sdk.Outcome<Res, Error, O>`, where the runtime's type is the response, or the union of the call's success and failure, according to whether `O` sets `throwOnError`; `startX` and `attachX` the same for the started and the attached call; a Broadcast op has `xBranches` and `xCollect`; the three streams have `x(options?, first?)` (`watch(request, options?)` for a request-stream) answering the runtime's stream types. A declared error is `{ readonly type: "InsufficientStock"; readonly error: pb0.InsufficientStock }`, the type being the message's name; the runtime adds the message, the retryability and `executed`. An op that declares none has the union `never`.

**Checks.** The stub calls `sdk.requireRuntime(REQUIRED_RUNTIME)` before it declares an op and assigns `true` to `sdk.RuntimeAdmits<typeof REQUIRED_RUNTIME>` ([ADR 0953](0953-a-stub-generated-for-another-runtime-fails-at-the-first-point-its-language-binds-it-to-the-runtime.md)). The key field's emptiness test is `isEmpty(request)`, which the runtime calls before it sends.

**The surface** the stub calls, which the TypeScript SDK declares (the generated module type-checks against these declarations under `tsc --strict`, `exactOptionalPropertyTypes` and `verbatimModuleSyntax`):

```ts
import type { Schema } from "@bufbuild/protobuf";
export interface CallOptions { onBehalfOf?: string; throwOnError?: boolean; timeoutMs?: number }
export type RuntimeAdmits<R extends string> = R extends "^0.1.0" ? true : never;
export declare function requireRuntime(range: string): void;
export declare function bytesFromBase64(text: string): Uint8Array;
export interface DeclaredErrors<E> {
  decode(typeName: string, payload: Uint8Array): E | undefined;
  encode(error: E): { typeName: string; payload: Uint8Array };
}
export interface OpSpec<Req, Res, E> {
  id: string; contentHash: string; requestType: string;
  request: Schema<Req>; response: Schema<Res>; errors: DeclaredErrors<E>;
  atLeastOnce?: boolean; keying?: "request" | "generated";
  keyField?: { path: string; isEmpty: (request: Req) => boolean };
  targetsGroup?: boolean; deprecated?: boolean;
}
export interface Op<Req, Res, E, Shape extends string> { readonly spec: OpSpec<Req, Res, E>; readonly shape: Shape }
export declare function unaryOp<Req, Res, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "unary">;
export declare function broadcastOp<Req, Res, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "broadcast">;
export declare function requestStreamOp<Req, Res, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "requestStream">;
export declare function streamRequestOp<Req, Res, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "streamRequest">;
export declare function channelOp<Req, Res, E>(spec: OpSpec<Req, Res, E>): Op<Req, Res, E, "channel">;
export type Outcome<R, E, O extends CallOptions> = O extends { throwOnError: true } ? R : { ok: true; value: R } | { ok: false; error: E };
export type StartOutcome<R, E, O extends CallOptions> = Promise<Outcome<R, E, O>>;
export type AttachOutcome<R, E, O extends CallOptions> = Outcome<R, E, O>;
export interface Branches<R, E> { readonly r?: R; readonly e?: E }
export interface Collected<R, E> { readonly r?: R; readonly e?: E }
export interface ServerStream<R, E> extends AsyncIterable<R> { readonly e?: E }
export interface ClientStream<I, R, E> { send(item: I): Promise<void>; readonly r?: R; readonly e?: E }
export interface BidiStream<I, R, E> extends AsyncIterable<R> { send(item: I): Promise<void>; readonly e?: E }
export declare class Ostrel {
  call<Req, Res, E, O extends CallOptions>(op: Op<Req, Res, E, "unary">, request: Req, options?: O): Promise<Outcome<Res, E, O>>;
  start<Req, Res, E, O extends CallOptions>(op: Op<Req, Res, E, "unary">, request: Req, options?: O): Promise<StartOutcome<Res, E, O>>;
  attach<Req, Res, E, O extends CallOptions>(op: Op<Req, Res, E, "unary">, callId: string, options?: O): Promise<AttachOutcome<Res, E, O>>;
  branches<Req, Res, E>(op: Op<Req, Res, E, "broadcast">, request: Req, options?: CallOptions): Promise<Branches<Res, E>>;
  collect<Req, Res, E>(op: Op<Req, Res, E, "broadcast">, request: Req, options?: CallOptions): Promise<Collected<Res, E>>;
  requestStream<Req, Res, E>(op: Op<Req, Res, E, "requestStream">, request: Req, options?: CallOptions): ServerStream<Res, E>;
  streamRequest<Req, Res, E>(op: Op<Req, Res, E, "streamRequest">, options?: CallOptions, first?: Req): ClientStream<Req, Res, E>;
  channel<Req, Res, E>(op: Op<Req, Res, E, "channel">, options?: CallOptions, first?: Req): BidiStream<Req, Res, E>;
}
export interface Ctx { readonly callId: string }
export interface Incoming<T> extends AsyncIterable<T> {}
export interface Sender<T> { send(item: T): Promise<void> }
export interface Handlers { readonly h: true }
export interface Handler<S extends string> { readonly s: S }
export declare function handlers(contentHash: string, descriptorSet: Uint8Array, entries: readonly Handler<string>[]): Handlers;
export declare function unaryHandler<Req, Res, E>(op: Op<Req, Res, E, "unary" | "broadcast">, run: (ctx: Ctx, request: Req) => Promise<Res>): Handler<"unary">;
export declare function requestStreamHandler<Req, Res, E>(op: Op<Req, Res, E, "requestStream">, run: (ctx: Ctx, request: Req, out: Sender<Res>) => Promise<void>): Handler<"rs">;
export declare function streamRequestHandler<Req, Res, E>(op: Op<Req, Res, E, "streamRequest">, run: (ctx: Ctx, items: Incoming<Req>) => Promise<Res>): Handler<"sr">;
export declare function channelHandler<Req, Res, E>(op: Op<Req, Res, E, "channel">, run: (ctx: Ctx, items: Incoming<Req>, out: Sender<Res>) => Promise<void>): Handler<"ch">;
```

## Consequences

The runtime's types decide what a caller sees; the stub adds only the contract's types. `RuntimeAdmits` is cheap to implement for a runtime whose version is a literal type and costs the SDK a build step that writes it; if that proves unreasonable, the import-time check alone stands. The stub is not formatted by prettier and is excluded from the SDK's lint, as generated code.
