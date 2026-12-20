import type { Message } from '@bufbuild/protobuf';
import type { GenMessage } from '@bufbuild/protobuf/codegenv2';

import type { Executed } from './codes.js';
import {
  channelServing,
  requestStreamServing,
  streamRequestServing,
  unaryServing,
} from './responder/answer.js';
import type { Ctx } from './responder/ctx.js';
import { servingKey, type Serving } from './responder/serving.js';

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
  /** Reads a response payload where the op does not carry protobuf, as a driver that carries bytes does; absent, the payload is a `response` message. */
  readonly decodeResponse?: (payload: Uint8Array) => Res;
  readonly errors: DeclaredErrors<E>;
  readonly atLeastOnce?: boolean;
  readonly keying?: 'request' | 'header' | 'generated';
  readonly keyField?: KeyField<Req>;
  readonly targetsGroup?: boolean;
  readonly deprecated?: boolean;
}

export type OpShape = 'unary' | 'broadcast' | 'requestStream' | 'streamRequest' | 'channel';

export interface Op<Req extends Message, Res extends Message, E, S extends OpShape> {
  readonly spec: OpSpec<Req, Res, E>;
  readonly shape: S;
}

function opOf<S extends OpShape>(shape: S) {
  return <Req extends Message, Res extends Message, E>(
    spec: OpSpec<Req, Res, E>,
  ): Op<Req, Res, E, S> => ({
    spec,
    shape,
  });
}

export const unaryOp = opOf('unary');
export const broadcastOp = opOf('broadcast');
export const requestStreamOp = opOf('requestStream');
export const streamRequestOp = opOf('streamRequest');
export const channelOp = opOf('channel');

/** An error a handler answers with, which the runtime encodes through the op's declared errors. */
export interface Declared<E> {
  readonly declared: E;
  readonly message: string | undefined;
  readonly retryable: boolean;
}

export function declared<E>(
  error: E,
  options: { readonly message?: string; readonly retryable?: boolean } = {},
): Declared<E> {
  return { declared: error, message: options.message, retryable: options.retryable ?? false };
}

export type { Ctx };
/** The items of the caller of a streaming call. Taking an item grants the caller credit for one more; reading throws what ends them. */
export type Incoming<T> = AsyncIterable<T>;
/** Where a handler writes the items of its call. `send` waits for the credit the caller grants. */
export interface Sender<T> {
  send(item: T): Promise<void>;
}

const handlersBrand: unique symbol = Symbol('ostrel.handlers');
const partsKey: unique symbol = Symbol('ostrel.handlers-parts');
const entryBrand: unique symbol = Symbol('ostrel.handler-entry');

export interface HandlerEntry<S extends OpShape> {
  readonly [entryBrand]: S;
  readonly [servingKey]: Serving;
}

interface Part {
  readonly contentHash: string;
  readonly descriptorSet: Uint8Array;
  readonly entries: readonly HandlerEntry<OpShape>[];
}

export interface Handlers {
  readonly [handlersBrand]: true;
  readonly [partsKey]: readonly [Part, ...Part[]];
  readonly contentHash: string;
  readonly descriptorSet: Uint8Array;
  readonly entries: readonly HandlerEntry<OpShape>[];
  /** The handlers of this and of another service of the same contract, served together. */
  and(other: Handlers): Handlers;
}

function handlersOf(parts: readonly [Part, ...Part[]]): Handlers {
  const [first] = parts;
  return {
    [handlersBrand]: true,
    [partsKey]: parts,
    contentHash: first.contentHash,
    descriptorSet: first.descriptorSet,
    entries: parts.flatMap((part) => part.entries),
    and: (other) => handlersOf([...parts, ...other[partsKey]]),
  };
}

export function handlers(
  contentHash: string,
  descriptorSet: Uint8Array,
  entries: readonly HandlerEntry<OpShape>[],
): Handlers {
  return handlersOf([{ contentHash, descriptorSet, entries }]);
}

/** The handlers of servings a driver writes by hand, which carry bytes where a generated handler carries messages. */
export function rawHandlers(
  contentHash: string,
  descriptorSet: Uint8Array,
  servings: readonly Serving[],
): Handlers {
  return handlers(
    contentHash,
    descriptorSet,
    servings.map((serving) => ({ [entryBrand]: serving.shape, [servingKey]: serving })),
  );
}

/** The contract-and-entries parts the handlers were made of, which the runtime checks and serves. */
export function handlerParts(handled: Handlers): readonly [Part, ...Part[]] {
  return handled[partsKey];
}

/** How the runtime runs the handler an entry holds. */
export function entryServing(entry: HandlerEntry<OpShape>): Serving {
  return entry[servingKey];
}

interface Entry<S extends OpShape, Op, Run> extends HandlerEntry<S> {
  readonly op: Op;
  readonly run: Run;
}

function entryOf<S extends OpShape, Op, Run>(
  shape: S,
  op: Op,
  run: Run,
  serving: Serving,
): Entry<S, Op, Run> {
  return { [entryBrand]: shape, [servingKey]: serving, op, run };
}

export function unaryHandler<Req extends Message, Res extends Message, E>(
  op: Op<Req, Res, E, 'unary' | 'broadcast'>,
  run: (ctx: Ctx, request: Req) => Promise<Res | Declared<E>>,
): HandlerEntry<'unary'> {
  return entryOf('unary', op, run, unaryServing(op.spec, run));
}

export function requestStreamHandler<Req extends Message, Res extends Message, E>(
  op: Op<Req, Res, E, 'requestStream'>,
  // eslint-disable-next-line @typescript-eslint/no-invalid-void-type -- a stub's handler returns `void`, which `undefined` does not accept
  run: (ctx: Ctx, request: Req, out: Sender<Res>) => Promise<void | Declared<E>>,
): HandlerEntry<'requestStream'> {
  return entryOf('requestStream', op, run, requestStreamServing(op.spec, run));
}

export function streamRequestHandler<Req extends Message, Res extends Message, E>(
  op: Op<Req, Res, E, 'streamRequest'>,
  run: (ctx: Ctx, items: Incoming<Req>) => Promise<Res | Declared<E>>,
): HandlerEntry<'streamRequest'> {
  return entryOf('streamRequest', op, run, streamRequestServing(op.spec, run));
}

export function channelHandler<Req extends Message, Res extends Message, E>(
  op: Op<Req, Res, E, 'channel'>,
  // eslint-disable-next-line @typescript-eslint/no-invalid-void-type -- a stub's handler returns `void`, which `undefined` does not accept
  run: (ctx: Ctx, items: Incoming<Req>, out: Sender<Res>) => Promise<void | Declared<E>>,
): HandlerEntry<'channel'> {
  return entryOf('channel', op, run, channelServing(op.spec, run));
}

const BASE64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

/** The bytes of a descriptor set a stub carries as base64. */
export function bytesFromBase64(text: string): Uint8Array {
  if (!BASE64.test(text)) {
    throw new RangeError('the descriptor set is no base64');
  }
  return Uint8Array.from(Buffer.from(text, 'base64'));
}

export type { Executed };
