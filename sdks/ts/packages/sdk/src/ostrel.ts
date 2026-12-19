import { create, fromBinary, type Message } from '@bufbuild/protobuf';

import { timeoutError, prepareCall, type CallDeps } from './call.js';
import { Client } from './client.js';
import type { CallHandle as AcceptedCall } from './handle.js';
import { isCallId } from './ids.js';
import { must } from './must.js';
import { CallSpan } from './propagation.js';
import {
  Failure,
  Interruption,
  OstrelCallError,
  isInterruption,
  failureOfCompletion,
  type Completion,
} from './outcome.js';
import type { Op, OpShape, CallOptions, OpSpec } from './ops.js';
import type { CallFailure, Result } from './result.js';
import type { CallSnapshot } from './snapshot.js';
import type { BidiStream, Branches, ClientStream, Collected, ServerStream } from './streams.js';
import { CallHeaderSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import type { Gateway } from './wire/gateway.js';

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
export type StartOutcome<R, E, O extends CallOptions> = WhenThrowing<
  O,
  CallHandle<R, E, O>,
  Result<CallHandle<R, E, O>, E>
>;
export type AttachOutcome<R, E, O extends CallOptions> = WhenThrowing<
  O,
  Attachment<R, E, O>,
  Result<Attachment<R, E, O>, E>
>;

export type Attachment<R, E, O extends CallOptions> =
  | { readonly running: true; readonly handle: CallHandle<R, E, O> }
  | { readonly running: false; readonly outcome: Outcome<R, E, O> };

/** Where a call stands, as a status read and a cancel report it. */
export type { CallSnapshot };

/** A call Ostrel accepted. */
export interface CallHandle<R, E, O extends CallOptions> {
  readonly callId: string;
  result(): Promise<Outcome<R, E, O>>;
  cancel(reason?: string): Promise<CallSnapshot>;
  detach(): Promise<void>;
}

/** The answer as the caller asked for it: thrown where `throwOnError` is the literal `true`, the result otherwise. */
function settle<O extends CallOptions, T, E>(
  options: O | undefined,
  result: Result<T, E>,
): WhenThrowing<O, T, Result<T, E>>;
function settle(options: CallOptions | undefined, result: Result<unknown, unknown>): unknown {
  if (options?.throwOnError !== true) {
    return result;
  }
  if (!result.ok) {
    throw new OstrelCallError(result.failure);
  }
  return result.value;
}

function failed<E>(failure: Failure): Result<never, E> {
  return { ok: false, failure: failureOfCompletion(failure) };
}

function unreadable<E>(reason: unknown, completion: Completion): Result<never, E> {
  const executed =
    completion.kind === 'failed'
      ? 'unknown'
      : completion.kind === 'declared'
        ? completion.error.executed
        : completion.executed;
  return failed(Failure.interrupted(Interruption.unreadableResponse(String(reason), executed)));
}

/** How a call ended, as the op's own types: its response, the error it declares, or the failure of the call. */
function resultOf<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  completion: Completion,
): Result<Res, E> {
  switch (completion.kind) {
    case 'failed':
      return { ok: false, failure: failureOfCompletion(completion.failure) };
    case 'response':
      try {
        return { ok: true, value: fromBinary(spec.response, completion.payload) };
      } catch (error) {
        return unreadable(error instanceof Error ? error.message : error, completion);
      }
    case 'declared': {
      const { error } = completion;
      let decoded: E | undefined;
      try {
        decoded = spec.errors.decode(error.typeName, error.payload);
      } catch (cause) {
        return unreadable(cause instanceof Error ? cause.message : cause, completion);
      }
      if (decoded === undefined) {
        return failed(
          Failure.interrupted(Interruption.undeclaredError(error.typeName, error.executed)),
        );
      }
      const failure: CallFailure<E> = {
        kind: 'declared',
        error: decoded,
        message: error.message === '' ? undefined : error.message,
        retryable: error.retryable,
        executed: error.executed,
      };
      return { ok: false, failure };
    }
  }
}

class OpHandle<
  Req extends Message,
  Res extends Message,
  E,
  O extends CallOptions,
> implements CallHandle<Res, E, O> {
  readonly #accepted: AcceptedCall;
  readonly #spec: OpSpec<Req, Res, E>;
  readonly #options: O | undefined;
  readonly #span: CallSpan | undefined;

  constructor(
    accepted: AcceptedCall,
    spec: OpSpec<Req, Res, E>,
    options: O | undefined,
    span?: CallSpan,
  ) {
    this.#accepted = accepted;
    this.#spec = spec;
    this.#options = options;
    this.#span = span;
  }

  get callId(): string {
    return this.#accepted.callId;
  }

  async result(): Promise<Outcome<Res, E, O>> {
    const completion = await this.#accepted.result(this.#options?.onProgress);
    if (completion.kind === 'declared') {
      this.#span?.failed('the op answered with a declared error');
    } else if (completion.kind === 'failed') {
      this.#span?.failed(`the call failed with ${completion.failure.code}`);
    }
    return settle(this.#options, resultOf(this.#spec, completion));
  }

  cancel(reason?: string): Promise<CallSnapshot> {
    return this.#accepted.cancel(reason);
  }

  detach(): Promise<void> {
    return this.#accepted.detach();
  }
}

/** Why an op of a shape this runtime does not call yet is refused. */
class NotBuilt extends Error {
  override readonly name = 'NotBuilt';

  /** What the call was made with, which the runtime does not use. */
  readonly given: readonly unknown[];

  constructor(shape: string, op: string, given: readonly unknown[]) {
    super(`a call of ${shape}, \`${op}\`, is not built in this version of the runtime`);
    this.given = given;
  }
}

/** The client a stub calls. */
export class Ostrel {
  readonly #client: Client;
  readonly #deps: CallDeps | undefined;

  constructor(gateway: Gateway, deps?: CallDeps) {
    this.#client = new Client(gateway);
    this.#deps = deps;
  }

  /** Submits the call and answers how it ended. */
  async call<Req extends Message, Res extends Message, E, O extends CallOptions = CallOptions>(
    op: Op<Req, Res, E, 'unary'>,
    request: Req,
    options?: O,
  ): Promise<Outcome<Res, E, O>> {
    const span = CallSpan.begin(op.spec.id);
    try {
      const started = await this.#started(op, request, options, span);
      if (!started.ok) {
        return settle<O, Res, E>(options, { ok: false, failure: started.failure });
      }
      return await started.value.result();
    } finally {
      span.end();
    }
  }

  /** Submits the call and answers once Ostrel accepted it. */
  async start<Req extends Message, Res extends Message, E, O extends CallOptions = CallOptions>(
    op: Op<Req, Res, E, 'unary'>,
    request: Req,
    options?: O,
  ): Promise<StartOutcome<Res, E, O>> {
    const span = CallSpan.begin(op.spec.id);
    try {
      return settle(options, await this.#started(op, request, options, span));
    } finally {
      span.end();
    }
  }

  /** Joins a call another stream or process started, which must be of the op. */
  async attach<Req extends Message, Res extends Message, E, O extends CallOptions = CallOptions>(
    op: Op<Req, Res, E, 'unary'>,
    callId: string,
    options?: O,
  ): Promise<AttachOutcome<Res, E, O>> {
    const refused = this.#refusedAttach(callId, options?.timeoutMs);
    if (refused !== undefined) {
      return settle(options, failed(refused));
    }
    const attached = await this.#client.attach(callId, {
      expectedOp: op.spec.id,
      ...(options?.timeoutMs === undefined ? {} : { timeoutMs: options.timeoutMs }),
    });
    if (!attached.ok) {
      return settle(options, failed(attached.failure));
    }
    const { value } = attached;
    return settle<O, Attachment<Res, E, O>, E>(options, {
      ok: true,
      value: value.running
        ? { running: true, handle: new OpHandle(value.handle, op.spec, options) }
        : { running: false, outcome: settle(options, resultOf(op.spec, value.completion)) },
    });
  }

  /** Asks Ostrel to stop the call, for every party waiting on it. */
  cancel(callId: string, reason?: string): Promise<CallSnapshot> {
    return this.#client.cancel(callId, reason);
  }

  /** Where the call stands, without waiting on it. */
  callStatus(callId: string, includeResult = false): Promise<CallSnapshot> {
    return this.#client.callStatus(callId, includeResult);
  }

  branches<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'broadcast'>,
    request: Req,
    options?: CallOptions,
  ): Promise<Branches<Res, E>> {
    return Promise.reject(new NotBuilt('a broadcast', op.spec.id, [request, options]));
  }

  collect<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'broadcast'>,
    request: Req,
    options?: CallOptions,
  ): Promise<Collected<Res, E>> {
    return Promise.reject(new NotBuilt('a broadcast', op.spec.id, [request, options]));
  }

  requestStream<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'requestStream'>,
    request: Req,
    options?: CallOptions,
  ): ServerStream<Res, E> {
    throw new NotBuilt('a request stream', op.spec.id, [request, options]);
  }

  streamRequest<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'streamRequest'>,
    options?: CallOptions,
    first?: Req,
  ): ClientStream<Req, Res, E> {
    throw new NotBuilt('a client stream', op.spec.id, [options, first]);
  }

  channel<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'channel'>,
    options?: CallOptions,
    first?: Req,
  ): BidiStream<Req, Res, E> {
    throw new NotBuilt('a channel', op.spec.id, [options, first]);
  }

  async #started<Req extends Message, Res extends Message, E, O extends CallOptions>(
    op: Op<Req, Res, E, OpShape>,
    request: Req,
    options: O | undefined,
    span: CallSpan,
  ): Promise<Result<OpHandle<Req, Res, E, O>, E>> {
    let prepared;
    try {
      prepared = prepareCall(op, request, options, this.#deps);
    } catch (error) {
      return failed(Failure.interrupted(must(error, isInterruption)));
    }
    const started = await this.#client.start({
      ...prepared,
      header: create(CallHeaderSchema, { ...prepared.header, trace: span.trace() }),
    });
    if (!started.ok) {
      span.failed(`the call failed with ${started.failure.code}`);
      return failed(started.failure);
    }
    span.accepted(started.value.callId);
    return { ok: true, value: new OpHandle(started.value, op.spec, options, span) };
  }

  #refusedAttach(callId: string, timeoutMs: number | undefined): Failure | undefined {
    if (!isCallId(callId)) {
      return Failure.interrupted(Interruption.invalidRequest(`\`${callId}\` is no call id`));
    }
    const why = timeoutMs === undefined ? undefined : timeoutError(timeoutMs);
    return why === undefined
      ? undefined
      : Failure.interrupted(
          Interruption.invalidRequest(`the timeout of the call is not valid: ${why}`),
        );
  }
}
