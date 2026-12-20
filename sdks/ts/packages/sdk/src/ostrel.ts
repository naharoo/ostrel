import { type Message } from '@bufbuild/protobuf';

import { timeoutError, prepareCall, type CallDeps } from './call.js';
import { BroadcastRun, collectedOf, decision } from './broadcast.js';
import { Client, type Started } from './client.js';
import { failed, resultOf } from './completion-result.js';
import type { CallHandle as AcceptedCall } from './handle.js';
import { isCallId } from './ids.js';
import { StreamCall } from './streaming.js';
import { BidiStreamOf, ClientStreamOf, ServerStreamOf } from './stream-handles.js';
import { must } from './must.js';
import { CallSpan } from './propagation.js';
import {
  Failure,
  Interruption,
  OstrelCallError,
  isInterruption,
  failureOfCompletion,
} from './outcome.js';
import type { Handlers, Op, OpShape, CallOptions, OpSpec } from './ops.js';
import type { Result } from './result.js';
import type { CallSnapshot } from './snapshot.js';
import type {
  BidiStream,
  BroadcastAttachment,
  Branches,
  ClientStream,
  Collected,
  ServerStream,
} from './streams.js';
import type { Gateway } from './wire/gateway.js';
import { RESPONDER_CAPABILITIES } from './responder/frames.js';
import { Serve } from './responder/serve.js';
import { openSession } from './wire/session-stream.js';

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
      this.#span?.failedWith(completion.failure.code);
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

/** The client a stub calls. */
export class Ostrel {
  readonly #gateway: Gateway;
  readonly #client: Client;
  readonly #broadcasts: Client;
  readonly #deps: CallDeps | undefined;

  constructor(gateway: Gateway, deps?: CallDeps) {
    this.#gateway = gateway;
    this.#client = new Client(gateway);
    this.#broadcasts = this.#client.following('branches');
    this.#deps = deps;
  }

  /**
   * A responder of these handlers, which serves through the Session of this client's gateway once it runs. It is built
   * and not yet running: set its group and capacity, then `run` it or `runUntil` a signal.
   */
  serve(handlers: Handlers): Serve {
    const link = this.#gateway.sessionLink;
    const capabilities = RESPONDER_CAPABILITIES.join(',');
    return new Serve(
      {
        time: this.#gateway.time,
        bounds: this.#gateway.bounds,
        backoff: this.#gateway.backoff,
        tokens: link.tokens,
        open: (hello, boundMs) => openSession(link, hello, capabilities, boundMs),
      },
      handlers,
    );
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

  /**
   * Submits a broadcast and answers once Ostrel accepted it, with its branches as they end. A broadcast that fails
   * before it is accepted has no branch to read: the promise is rejected with the failure.
   */
  async branches<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'broadcast'>,
    request: Req,
    options?: CallOptions,
  ): Promise<Branches<Res, E>> {
    const started = await this.#broadcastStarted(op, request, options);
    if (!started.ok) {
      throw new OstrelCallError(failureOfCompletion(started.failure));
    }
    return new BroadcastRun(started.value, op.spec, options);
  }

  /**
   * Joins a broadcast another stream or process started, which must be of the op: its branches as they end, or how it
   * ended where it had ended already, which carries no branch (the attachment holds the completion only).
   */
  async attachBranches<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'broadcast'>,
    callId: string,
    options?: CallOptions,
  ): Promise<BroadcastAttachment<Res, E>> {
    const refused = this.#refusedAttach(callId, options?.timeoutMs);
    if (refused !== undefined) {
      throw new OstrelCallError(failureOfCompletion(refused));
    }
    const attached = await this.#broadcasts.attach(callId, {
      expectedOp: op.spec.id,
      ...(options?.timeoutMs === undefined ? {} : { timeoutMs: options.timeoutMs }),
    });
    if (!attached.ok) {
      throw new OstrelCallError(failureOfCompletion(attached.failure));
    }
    const { value } = attached;
    if (value.running) {
      return { running: true, branches: new BroadcastRun(value.handle, op.spec, options) };
    }
    const { received = [], listed = [] } = value.branches ?? {};
    if (value.completion.kind === 'failed' && received.length === 0 && listed.length === 0) {
      throw new OstrelCallError(failureOfCompletion(value.completion.failure));
    }
    const finished = decision(received, value.completion, listed);
    if (finished.completion.kind === 'failed' && !finished.decided) {
      throw new OstrelCallError(failureOfCompletion(finished.completion.failure));
    }
    return { running: false, collected: collectedOf(op.spec, callId, finished) };
  }

  /** Submits a broadcast and waits for how it ended, with every branch of it. */
  async collect<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'broadcast'>,
    request: Req,
    options?: CallOptions,
  ): Promise<Collected<Res, E>> {
    const started = await this.#broadcastStarted(op, request, options);
    if (started.ok) {
      return await new BroadcastRun(started.value, op.spec, options).collect();
    }
    const failure = failureOfCompletion(started.failure);
    if (options?.throwOnError === true) {
      throw new OstrelCallError(failure);
    }
    return {
      callId: undefined,
      branches: [],
      decided: false,
      outcome: { ok: false, failure },
    };
  }

  /** Opens a request-stream, whose items the responder sends for the request. */
  requestStream<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'requestStream'>,
    request: Req,
    options?: CallOptions,
  ): ServerStream<Res, E> {
    return new ServerStreamOf(
      new StreamCall({ gateway: this.#gateway, op, request, options, deps: this.#deps }),
    );
  }

  /** Opens a stream-request, whose items the caller sends for one response; `first` is its first item. */
  streamRequest<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'streamRequest'>,
    options?: CallOptions,
    first?: Req,
  ): ClientStream<Req, Res, E> {
    return new ClientStreamOf(
      new StreamCall({ gateway: this.#gateway, op, request: first, options, deps: this.#deps }),
    );
  }

  /** Opens a channel, with items in both directions; `first` is the first item the caller sends. */
  channel<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'channel'>,
    options?: CallOptions,
    first?: Req,
  ): BidiStream<Req, Res, E> {
    return new BidiStreamOf(
      new StreamCall({ gateway: this.#gateway, op, request: first, options, deps: this.#deps }),
    );
  }

  /** Submits a broadcast inside the `ostrel.call` span of the context the caller is in, which ends once the open returns. */
  async #broadcastStarted<Req extends Message, Res extends Message, E>(
    op: Op<Req, Res, E, 'broadcast'>,
    request: Req,
    options: CallOptions | undefined,
  ): Promise<Started<AcceptedCall>> {
    const span = CallSpan.begin(op.spec.id);
    try {
      let prepared;
      try {
        prepared = prepareCall(op, request, options, this.#deps);
      } catch (error) {
        const failure = Failure.interrupted(must(error, isInterruption));
        span.failedWith(failure.code);
        return { ok: false, failure };
      }
      return await this.#broadcasts.startIn(span, prepared);
    } finally {
      span.end();
    }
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
    const started = await this.#client.startIn(span, prepared);
    if (!started.ok) {
      return failed(started.failure);
    }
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
