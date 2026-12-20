import { create, isMessage, toBinary } from '@bufbuild/protobuf';
import { BytesValueSchema, type BytesValue } from '@bufbuild/protobuf/wkt';

import { DEFAULT_DEPS, type CallDeps } from './call.js';
import { isOpId } from './ids.js';
import { must } from './must.js';
import { Ostrel } from './ostrel.js';
import {
  broadcastOp,
  channelOp,
  requestStreamOp,
  streamRequestOp,
  type CallOptions,
  type Op,
  type OpShape,
  type OpSpec,
} from './ops.js';
import { OstrelCallError } from './outcome.js';
import { RawArgumentError } from './raw-call.js';
import { reasonOf, snapshotOf } from './raw-snapshot.js';
import type { RawCompletion, RawSnapshot } from './raw.js';
import type { CallSnapshot } from './snapshot.js';
import type { CallFailure, OstrelFailure, Result } from './result.js';
import type { BranchResult, Branches, Collected } from './streams.js';
import type { Gateway } from './wire/gateway.js';

/** A streaming call of an op named by its id: the payloads are whatever bytes the caller gives. */
export interface RawStreamCall {
  readonly op: string;
  /** The request of a request-stream; the first item of a stream-request or a channel is `firstItem`. */
  readonly payload?: Uint8Array;
  /** The call is opened with no request, for a streaming op whose items are sent afterwards. */
  readonly opening?: boolean;
  /** The first request item, which the header of the call carries. */
  readonly firstItem?: Uint8Array;
  readonly timeoutMs?: number;
  readonly onBehalfOf?: string;
  readonly targetGroup?: string;
  readonly metadata?: Readonly<Record<string, string>>;
  readonly requestType?: string;
}

/** What a streaming call or a branch ended with besides a response: the error its op declares, or the failure. */
export type RawEnd = Exclude<RawCompletion, { readonly kind: 'response' }>;

/** The next thing a call that answers in items has: an item, or how it ended (nothing for a clean end). */
export type RawItem = { readonly item: Uint8Array } | { readonly ended: RawEnd | undefined };

export interface RawBranch {
  readonly group: string;
  readonly completion: RawCompletion;
}

export interface RawCollected {
  readonly outcome: RawCompletion;
  readonly branches: readonly RawBranch[];
}

export type RawOpened<T> =
  | { readonly ok: true; readonly callId: string; readonly stream: T }
  | { readonly ok: false; readonly failure: OstrelFailure };

export type RawBroadcastStarted =
  | { readonly ok: true; readonly broadcast: RawBroadcast }
  | { readonly ok: false; readonly failure: OstrelFailure };

export type RawBroadcastAttachment =
  | { readonly ok: true; readonly running: true; readonly broadcast: RawBroadcast }
  | { readonly ok: true; readonly running: false; readonly collected: RawCollected }
  | { readonly ok: false; readonly failure: OstrelFailure };

interface RawDeclared {
  readonly type: string;
  readonly payload: Uint8Array;
}

const rawOf = (value: Uint8Array): BytesValue => create(BytesValueSchema, { value });

/** Gives the bytes of a raw payload as they are, and any other message as protobuf. */
const serialize: NonNullable<CallDeps['serialize']> = (schema, message) =>
  isMessage(message, BytesValueSchema) ? message.value : toBinary(schema, message);

export function specOf(
  call: Pick<RawStreamCall, 'op' | 'requestType'>,
): OpSpec<BytesValue, BytesValue, RawDeclared> {
  return {
    id: call.op,
    contentHash: '',
    requestType: call.requestType ?? '',
    request: BytesValueSchema,
    response: BytesValueSchema,
    decodeResponse: rawOf,
    errors: {
      decode: (type, payload) => ({ type, payload }),
      encode: (error) => ({ typeName: error.type, payload: error.payload }),
    },
    targetsGroup: true,
  };
}

function optionsOf(call: RawStreamCall): CallOptions {
  return {
    ...(call.timeoutMs === undefined ? {} : { timeoutMs: call.timeoutMs }),
    ...(call.onBehalfOf === undefined ? {} : { onBehalfOf: call.onBehalfOf }),
    ...(call.targetGroup === undefined ? {} : { targetGroup: call.targetGroup }),
    ...(call.metadata === undefined ? {} : { metadata: call.metadata }),
  };
}

function opOf<S extends OpShape>(
  make: (
    spec: OpSpec<BytesValue, BytesValue, RawDeclared>,
  ) => Op<BytesValue, BytesValue, RawDeclared, S>,
  call: RawStreamCall,
): Op<BytesValue, BytesValue, RawDeclared, S> {
  if (!isOpId(call.op)) {
    throw new RawArgumentError(`\`${call.op}\` is no op`);
  }
  return make(specOf(call));
}

function endOf(failure: CallFailure<RawDeclared>): RawEnd {
  return failure.kind === 'declared'
    ? {
        kind: 'declared',
        type: failure.error.type,
        payload: new Uint8Array(failure.error.payload),
        retryable: failure.retryable,
        message: failure.message ?? '',
        executed: failure.executed,
      }
    : { kind: 'failed', failure };
}

function completionOf(result: Result<BytesValue, RawDeclared>): RawCompletion {
  return result.ok
    ? { kind: 'response', payload: new Uint8Array(result.value.value) }
    : endOf(result.failure);
}

function isOstrelFailure(value: unknown): value is OstrelFailure {
  return typeof value === 'object' && value !== null && 'kind' in value && value.kind === 'ostrel';
}

function isCallError(value: unknown): value is OstrelCallError {
  return value instanceof OstrelCallError;
}

/** The failure of Ostrel a call that was never accepted ended with; anything else is a bug of the sdk. */
export function neverAccepted(result: Result<unknown, RawDeclared>): OstrelFailure {
  return must(result.ok ? result : result.failure, isOstrelFailure);
}

function thrownFailure(error: unknown): OstrelFailure {
  return must(must(error, isCallError).failure, isOstrelFailure);
}

interface Openable {
  callId(): Promise<string | undefined>;
  result(): Promise<Result<unknown, RawDeclared>>;
}

async function opened<T>(stream: Openable, build: () => T): Promise<RawOpened<T>> {
  const callId = await stream.callId();
  return callId === undefined
    ? { ok: false, failure: neverAccepted(await stream.result()) }
    : { ok: true, callId, stream: build() };
}

interface Cancels {
  cancel(reason?: string): Promise<CallSnapshot | undefined>;
}

function isSnapshot(value: unknown): value is CallSnapshot {
  return !(value instanceof Error);
}

/** Asks Ostrel to stop a call that was accepted, and answers where the node says it stands. */
async function cancelled(stream: Cancels, reason: string | undefined): Promise<RawSnapshot> {
  const snapshot = await stream.cancel(reasonOf(reason));
  return snapshotOf(
    must(snapshot ?? new Error('a raw stream is made of an accepted call'), isSnapshot),
  );
}

interface ReadsItems extends Cancels {
  [Symbol.asyncIterator](): AsyncIterator<BytesValue, undefined>;
  result(): Promise<Result<void, RawDeclared>>;
}

/** The items a responder sends, as the bytes it sent them in. */
export class RawItems {
  readonly #stream: ReadsItems;
  readonly #iterator: AsyncIterator<BytesValue, undefined>;

  constructor(stream: ReadsItems) {
    this.#stream = stream;
    this.#iterator = stream[Symbol.asyncIterator]();
  }

  async next(): Promise<RawItem> {
    const step = await this.#iterator.next();
    if (!step.done) {
      return { item: new Uint8Array(step.value.value) };
    }
    const result = await this.#stream.result();
    return { ended: result.ok ? undefined : endOf(result.failure) };
  }

  cancel(reason?: string): Promise<RawSnapshot> {
    return cancelled(this.#stream, reason);
  }
}

interface SendsItems {
  send(item: BytesValue): Promise<void>;
  close(): Promise<void>;
  abandonSender(): Promise<void>;
}

/** The sending half of a stream-request or a channel. */
export class RawSender {
  readonly #stream: SendsItems;

  constructor(stream: SendsItems) {
    this.#stream = stream;
  }

  send(item: Uint8Array): Promise<void> {
    return this.#stream.send(rawOf(item));
  }

  close(): Promise<void> {
    return this.#stream.close();
  }

  /** Gives the sender up before it was closed, as a dropped Rust sender is: the call is cancelled. */
  abandon(): Promise<void> {
    return this.#stream.abandonSender();
  }
}

interface RespondsOnce extends Cancels {
  result(): Promise<Result<BytesValue, RawDeclared>>;
}

/** The response of a stream-request. */
export class RawResponse {
  readonly #stream: RespondsOnce;

  constructor(stream: RespondsOnce) {
    this.#stream = stream;
  }

  cancel(reason?: string): Promise<RawSnapshot> {
    return cancelled(this.#stream, reason);
  }

  async result(): Promise<RawCompletion> {
    return completionOf(await this.#stream.result());
  }
}

function branchOf(branch: BranchResult<BytesValue, RawDeclared>): RawBranch {
  return {
    group: branch.responder,
    completion: branch.ok
      ? { kind: 'response', payload: new Uint8Array(branch.value.value) }
      : endOf(branch.failure),
  };
}

function collectedOf(collected: Collected<BytesValue, RawDeclared>): RawCollected {
  return {
    outcome: completionOf(collected.outcome),
    branches: collected.branches.map(branchOf),
  };
}

/** A broadcast as its caller follows it. */
export class RawBroadcast {
  readonly #branches: Branches<BytesValue, RawDeclared>;
  readonly #iterator: AsyncIterator<BranchResult<BytesValue, RawDeclared>>;

  constructor(branches: Branches<BytesValue, RawDeclared>) {
    this.#branches = branches;
    this.#iterator = branches[Symbol.asyncIterator]();
  }

  get callId(): string {
    return this.#branches.callId;
  }

  /** The next branch as it ends, or nothing once the branches are read. */
  async next(): Promise<RawBranch | undefined> {
    const step = await this.#iterator.next();
    return step.done === true ? undefined : branchOf(step.value);
  }

  async collect(): Promise<RawCollected> {
    return collectedOf(await this.#branches.collect());
  }
}

/** The streaming calls and the broadcast of ops named by their ids, which carry payloads as bytes. */
export class RawStreams {
  readonly #ostrel: Ostrel;

  constructor(gateway: Gateway) {
    this.#ostrel = new Ostrel(gateway, { ...DEFAULT_DEPS, serialize });
  }

  async requestStream(call: RawStreamCall): Promise<RawOpened<RawItems>> {
    const op = opOf(requestStreamOp<BytesValue, BytesValue, RawDeclared>, call);
    const stream = this.#ostrel.requestStream(
      op,
      rawOf(call.payload ?? new Uint8Array()),
      optionsOf(call),
    );
    return opened(stream, () => new RawItems(stream));
  }

  async streamRequest(
    call: RawStreamCall,
  ): Promise<RawOpened<{ sender: RawSender; response: RawResponse }>> {
    const op = opOf(streamRequestOp<BytesValue, BytesValue, RawDeclared>, call);
    const stream = this.#ostrel.streamRequest(op, optionsOf(call), firstOf(call));
    return opened(stream, () => ({
      sender: new RawSender(stream),
      response: new RawResponse(stream),
    }));
  }

  async channel(call: RawStreamCall): Promise<RawOpened<{ sender: RawSender; items: RawItems }>> {
    const op = opOf(channelOp<BytesValue, BytesValue, RawDeclared>, call);
    const stream = this.#ostrel.channel(op, optionsOf(call), firstOf(call));
    return opened(stream, () => ({ sender: new RawSender(stream), items: new RawItems(stream) }));
  }

  async startBroadcast(call: RawStreamCall): Promise<RawBroadcastStarted> {
    const op = opOf(broadcastOp<BytesValue, BytesValue, RawDeclared>, call);
    try {
      const branches = await this.#ostrel.branches(
        op,
        rawOf(call.payload ?? new Uint8Array()),
        optionsOf(call),
      );
      return { ok: true, broadcast: new RawBroadcast(branches) };
    } catch (error) {
      return { ok: false, failure: thrownFailure(error) };
    }
  }

  async attachBroadcast(
    callId: string,
    options: { readonly timeoutMs?: number },
  ): Promise<RawBroadcastAttachment> {
    const op = broadcastOp<BytesValue, BytesValue, RawDeclared>(specOf({ op: '' }));
    try {
      // An attach names no op: the empty id of this op is the header's "none expected".
      const attached = await this.#ostrel.attachBranches(op, callId, {
        ...(options.timeoutMs === undefined ? {} : { timeoutMs: options.timeoutMs }),
      });
      return attached.running
        ? { ok: true, running: true, broadcast: new RawBroadcast(attached.branches) }
        : { ok: true, running: false, collected: collectedOf(attached.collected) };
    } catch (error) {
      return { ok: false, failure: thrownFailure(error) };
    }
  }
}

function firstOf(call: RawStreamCall): BytesValue | undefined {
  return call.firstItem === undefined ? undefined : rawOf(call.firstItem);
}
