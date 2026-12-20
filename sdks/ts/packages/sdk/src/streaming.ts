import { create, toBinary, type Message } from '@bufbuild/protobuf';

import { CallSpan } from './propagation.js';
import { prepareCall, serializerOf, type CallDeps, type PreparedCall } from './call.js';
import { cancelCall } from './handle.js';
import type { CallSnapshot } from './snapshot.js';
import { must } from './must.js';
import type { CallOptions, Op, OpSpec } from './ops.js';
import { failedResultOf, reasonOf, responseOf, resultOf } from './completion-result.js';
import {
  Failure,
  Interruption,
  OstrelCallError,
  ProtocolViolation,
  StreamBroken,
  isInterruption,
  type Completion,
} from './outcome.js';
import type { Result } from './result.js';
import { readStreamFrame, type StreamAccepted, type StreamRead } from './stream-read.js';
import { StreamSendError } from './streams.js';
import { isStreamEnded, type CallStream, type Ended } from './wire/call-stream.js';
import {
  CallHeaderSchema,
  CancelCallSchema,
  CreditsSchema,
  HalfCloseSchema,
  InvokeClientFrameSchema,
  ItemSchema,
  type InvokeClientFrame,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { isRpcFailed, type Gateway } from './wire/gateway.js';

/** What the cancel frame says where the sender was given up before it was closed, in the words the Rust sender writes. */
const DROPPED_SENDER = 'the sender was dropped before it was closed';

/** The exchange patterns a streaming call has. */
export type StreamPattern = 'requestStream' | 'streamRequest' | 'channel';

type Frame = NonNullable<InvokeClientFrame['frame']>;

function failedWith(interruption: Interruption): Extract<Completion, { kind: 'failed' }> {
  return { kind: 'failed', failure: Failure.interrupted(interruption) };
}

function brokeWith(ended: Ended): Completion {
  return failedWith(
    'broken' in ended
      ? Interruption.streamLost(ended.broken)
      : Interruption.protocol(ended.violation),
  );
}

function beforeAcceptance(ended: Ended): Extract<Completion, { kind: 'failed' }> {
  return failedWith(
    'broken' in ended
      ? Interruption.beforeAccepted(ended.broken)
      : Interruption.protocol(ended.violation),
  );
}

/** What the unused part of the grant of `up` is: the items and the bytes the node granted that were not used. */
class Credit {
  #items: number;
  #bytes: number;

  constructor(items: number, bytes: number) {
    this.#items = items;
    this.#bytes = bytes;
  }

  add(items: number, bytes: number): void {
    this.#items = Math.min(this.#items + items, Number.MAX_SAFE_INTEGER);
    this.#bytes = Math.min(this.#bytes + bytes, Number.MAX_SAFE_INTEGER);
  }

  /** Uses one item of `length` bytes if the credit covers both, and leaves the credit as it was if not. */
  tryTake(length: number): boolean {
    if (this.#items === 0 || this.#bytes < length) {
      return false;
    }
    this.#items -= 1;
    this.#bytes -= length;
    return true;
  }
}

/**
 * The call of `op` as a streaming call is opened: the same refusals as any call, and a progress observer, which a call
 * that lists no `progress` capability is never sent a report for.
 */
export function prepareStreaming<Req extends Message, Res extends Message, E>(
  op: Op<Req, Res, E, StreamPattern>,
  request: Req | undefined,
  options: CallOptions | undefined,
  deps: CallDeps | undefined,
): PreparedCall {
  if (options?.onProgress !== undefined) {
    throw Interruption.invalidRequest(
      `a progress observer cannot be given: a streaming call of \`${op.spec.id}\` reports no progress`,
    );
  }
  return prepareCall(op, request, options, deps);
}

export interface StreamCallInit<Req extends Message, Res extends Message, E> {
  readonly gateway: Gateway;
  readonly op: Op<Req, Res, E, StreamPattern>;
  /** The request of a request-stream, or the first item of a stream-request or a channel where one is named. */
  readonly request: Req | undefined;
  readonly options: CallOptions | undefined;
  readonly deps: CallDeps | undefined;
}

/**
 * One streaming call as its caller holds it. A streaming call is sent once, and is never submitted or attached to again:
 * a stream that breaks ends the call as interrupted, with the execution unknown. What the stream carries is read whether
 * or not anyone takes it, so that credit and a silent gateway are noticed while a consumer is slow.
 */
export class StreamCall<Req extends Message, Res extends Message, E> {
  readonly #init: StreamCallInit<Req, Res, E>;
  readonly #opened: Promise<StreamAccepted | undefined>;
  readonly #items: Uint8Array[] = [];
  #stream: CallStream | undefined;
  #credit = new Credit(0, 0);
  #windowBytes = 0;
  #nextSeq = 1;
  #closed = false;
  #end: Completion | undefined;
  #changed: { promise: Promise<void>; resolve: () => void } | undefined;
  #writing: Promise<unknown> = Promise.resolve();

  constructor(init: StreamCallInit<Req, Res, E>) {
    this.#init = init;
    this.#opened = this.#open();
  }

  get #pattern(): StreamPattern {
    return this.#init.op.shape;
  }

  get #spec(): OpSpec<Req, Res, E> {
    return this.#init.op.spec;
  }

  get #receivesItems(): boolean {
    return this.#pattern !== 'streamRequest';
  }

  get #sendsItems(): boolean {
    return this.#pattern !== 'requestStream';
  }

  /** The id of the call Ostrel accepted, or nothing where the call was not accepted. */
  async callId(): Promise<string | undefined> {
    return (await this.#opened)?.callId;
  }

  /** Asks Ostrel to stop the call; where it was never accepted there is no call to stop. */
  async cancel(reason?: string): Promise<CallSnapshot | undefined> {
    const accepted = await this.#opened;
    return accepted === undefined
      ? undefined
      : await cancelCall(this.#init.gateway, { callId: accepted.callId }, reason);
  }

  /** Stops reading the call: its stream is closed, which the node reads as the caller leaving. */
  abandon(): void {
    if (this.#end !== undefined) {
      return;
    }
    this.#end = failedWith(Interruption.streamLost(StreamBroken.abandoned()));
    this.#stream?.abandon();
    this.#notify();
  }

  /** The next item the responder sent, or nothing once the call ended. A decoded item grants the responder its credit. */
  async next(): Promise<Res | undefined> {
    const payload = await this.#take();
    if (payload === undefined) {
      return undefined;
    }
    try {
      return responseOf(this.#spec, payload);
    } catch (error) {
      this.#fail(failedWith(Interruption.unreadableResponse(reasonOf(error), 'unknown')));
      return undefined;
    }
  }

  /** How the call ended, once the items that were not taken are taken and dropped. */
  async resultOfItems(): Promise<Result<void, E>> {
    while ((await this.#take()) !== undefined) {
      // the items are not wanted: they are taken so that the responder is granted the credit to go on
    }
    return this.endOfItems();
  }

  /** How the call that answers in items ended: nothing where it ended `OK` with no payload. */
  endOfItems(): Result<void, E> {
    const end = this.#requiredEnd();
    if (end.kind !== 'response') {
      return failedResultOf(this.#spec, end);
    }
    return end.payload.length === 0
      ? { ok: true, value: undefined }
      : failedResultOf(
          this.#spec,
          failedWith(Interruption.protocol(ProtocolViolation.payloadOnAStreamEnd())),
        );
  }

  /** The response of a stream-request, once the call ended. */
  async response(): Promise<Result<Res, E>> {
    while (this.#end === undefined) {
      await this.#arrival();
    }
    return resultOf(this.#spec, this.#end);
  }

  /** Throws the failure of a result where the caller asked for errors to be thrown. */
  thrownIf(result: Result<unknown, E>): void {
    if (this.#init.options?.throwOnError === true && !result.ok) {
      throw new OstrelCallError(result.failure);
    }
  }

  /** Writes one item once the grant of `up` covers it, waiting for credit while it does not. */
  send(item: Req): Promise<void> {
    return this.#serialised(async () => {
      const accepted = await this.#opened;
      if (this.#closed) {
        throw StreamSendError.closed();
      }
      const payload = serializerOf(this.#init.deps)(this.#spec.request, item);
      if (this.#windowBytes > 0 && payload.length > this.#windowBytes) {
        throw StreamSendError.largerThanTheWindow(payload.length, this.#windowBytes);
      }
      await this.#takeCredit(payload.length, accepted);
      const seq = this.#nextSeq;
      this.#nextSeq += 1;
      await this.#write({
        case: 'item',
        value: create(ItemSchema, { seq: BigInt(seq), payload }),
      });
    });
  }

  /** Half-closes `up`: the caller sends nothing more. It needs no credit. */
  close(): Promise<void> {
    return this.#serialised(async () => {
      await this.#opened;
      if (this.#closed) {
        throw StreamSendError.closed();
      }
      if (this.#end !== undefined) {
        throw StreamSendError.ended();
      }
      this.#closed = true;
      await this.#write({
        case: 'halfClose',
        value: create(HalfCloseSchema, { seq: BigInt(this.#nextSeq) }),
      });
    });
  }

  /**
   * Gives the sending half up before it was closed, as dropping the sender does in Rust: the call is cancelled, with a
   * cancel frame on its stream. Nothing is written where the sender was closed, and a call that ended has its stream cancelled
   * with it, so nothing reaches the node.
   */
  abandonSender(): Promise<void> {
    return this.#serialised(async () => {
      await this.#opened;
      if (this.#closed) {
        return;
      }
      this.#closed = true;
      await this.#write({
        case: 'cancel',
        value: create(CancelCallSchema, { reason: DROPPED_SENDER }),
      });
    });
  }

  async #open(): Promise<StreamAccepted | undefined> {
    const { op } = this.#init;
    const span = CallSpan.begin(op.spec.id);
    try {
      return await this.#opened_(span);
    } finally {
      span.end();
    }
  }

  async #opened_(span: CallSpan): Promise<StreamAccepted | undefined> {
    const { gateway, op, request, options, deps } = this.#init;
    let prepared: PreparedCall;
    try {
      prepared = prepareStreaming(op, request, options, deps);
    } catch (error) {
      return this.#unaccepted(failedWith(must(error, isInterruption)), span);
    }
    let opened;
    try {
      opened = await gateway.invokeStreaming(
        create(CallHeaderSchema, { ...prepared.header, trace: span.trace() }),
      );
    } catch (error) {
      return this.#unaccepted(failedWith(must(error, isRpcFailed).beforeAccepted()), span);
    }
    const { stream } = opened;
    let read: StreamRead;
    try {
      read = await readStreamFrame(stream);
    } catch (error) {
      stream.abandon();
      return this.#unaccepted(beforeAcceptance(must(error, isStreamEnded).ended), span);
    }
    const refused = this.#refusal(read);
    if (refused !== undefined || read.kind !== 'accepted') {
      stream.abandon();
      return this.#unaccepted(
        refused ?? failedWith(Interruption.protocol(ProtocolViolation.completedBeforeAccepted())),
        span,
      );
    }
    if (this.#end !== undefined) {
      stream.abandon();
      return undefined;
    }
    const { call } = read;
    this.#stream = stream;
    this.#windowBytes = call.upCreditBytes;
    this.#credit = new Credit(call.upCredits, call.upCreditBytes);
    if (this.#sendsItems && prepared.header.payload !== undefined) {
      this.#credit.tryTake(prepared.header.payload.length);
      this.#nextSeq = 2;
    }
    span.accepted(call.callId);
    void this.#pump(stream);
    return call;
  }

  /** How a frame that came before the call was accepted ends it, if it does. */
  #refusal(read: StreamRead): Extract<Completion, { kind: 'failed' }> | undefined {
    switch (read.kind) {
      case 'accepted':
        return undefined;
      case 'completed':
        return read.completion.kind === 'failed' ? read.completion : undefined;
      case 'item':
        return failedWith(Interruption.protocol(ProtocolViolation.beforeAccepted('an item')));
      case 'credits':
        return failedWith(Interruption.protocol(ProtocolViolation.beforeAccepted('credits')));
    }
  }

  #unaccepted(
    completion: Extract<Completion, { kind: 'failed' }>,
    span: CallSpan,
  ): StreamAccepted | undefined {
    span.failedWith(completion.failure.code);
    this.#fail(completion);
    return undefined;
  }

  /** Reads the stream until it ends, whether or not anyone takes what it carries. */
  async #pump(stream: CallStream): Promise<void> {
    let completion: Completion | undefined;
    while (completion === undefined) {
      let read: StreamRead;
      try {
        read = await readStreamFrame(stream);
      } catch (error) {
        completion = brokeWith(must(error, isStreamEnded).ended);
        break;
      }
      completion = this.#absorbed(read);
    }
    if (this.#end === undefined) {
      this.#fail(completion);
    }
  }

  /** What a frame does to the call: it ends it, or it is kept for whoever reads it. */
  #absorbed(read: StreamRead): Completion | undefined {
    switch (read.kind) {
      case 'item':
        if (!this.#receivesItems) {
          return failedWith(Interruption.protocol(ProtocolViolation.unexpectedFrame('an item')));
        }
        this.#items.push(read.payload);
        this.#notify();
        return undefined;
      case 'credits':
        if (!this.#sendsItems) {
          return failedWith(Interruption.protocol(ProtocolViolation.unexpectedFrame('credits')));
        }
        this.#credit.add(read.items, read.bytes);
        this.#notify();
        return undefined;
      case 'accepted':
        return failedWith(Interruption.protocol(ProtocolViolation.acceptedTwice()));
      case 'completed':
        return read.completion;
    }
  }

  #fail(completion: Completion): void {
    this.#end ??= completion;
    this.#stream?.abandon();
    this.#notify();
  }

  /** How the call ended; a consumer reads it only once nothing more can be taken, which is once the call ended. */
  #requiredEnd(): Completion {
    return this.#end ?? failedWith(Interruption.streamLost(StreamBroken.abandoned()));
  }

  async #take(): Promise<Uint8Array | undefined> {
    for (;;) {
      const item = this.#items.shift();
      if (item !== undefined) {
        this.#grant(item.length);
        return item;
      }
      if (this.#end !== undefined) {
        return undefined;
      }
      await this.#arrival();
    }
  }

  /** Tells the responder the consumer took one item of `length` bytes. */
  #grant(length: number): void {
    if (this.#end === undefined) {
      void this.#stream?.write(
        toFrame({
          case: 'credits',
          value: create(CreditsSchema, { items: 1, bytes: BigInt(length) }),
        }),
      );
    }
  }

  async #takeCredit(length: number, accepted: StreamAccepted | undefined): Promise<void> {
    for (;;) {
      if (this.#end !== undefined || accepted === undefined) {
        throw StreamSendError.ended();
      }
      if (this.#credit.tryTake(length)) {
        return;
      }
      await this.#arrival();
    }
  }

  async #write(frame: Frame): Promise<void> {
    await this.#stream?.write(toFrame(frame));
  }

  /** Runs `step` after every send and close before it, so that the items keep their order. */
  #serialised(step: () => Promise<void>): Promise<void> {
    const running = this.#writing.then(step);
    this.#writing = running.catch(() => undefined);
    return running;
  }

  #arrival(): Promise<void> {
    this.#changed ??= (() => {
      let resolve!: () => void;
      const promise = new Promise<void>((done) => {
        resolve = done;
      });
      return { promise, resolve };
    })();
    return this.#changed.promise;
  }

  #notify(): void {
    const changed = this.#changed;
    this.#changed = undefined;
    changed?.resolve();
  }
}

function toFrame(frame: Frame): Uint8Array {
  return toBinary(InvokeClientFrameSchema, create(InvokeClientFrameSchema, { frame }));
}
