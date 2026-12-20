import { create } from '@bufbuild/protobuf';

import {
  Sendings,
  withTimeout,
  isRpcFailed,
  type Following,
  type Gateway,
  type Opened,
} from './wire/gateway.js';
import type { PreparedCall } from './call.js';
import { readFrame } from './conversation.js';
import { readBroadcastFrame } from './stream-read.js';
import { cancelCall, CallHandle, leftMs } from './handle.js';
import { durationOfMs } from './duration.js';
import {
  Failure,
  Interruption,
  ProtocolViolation,
  StreamBroken,
  type Completion,
} from './outcome.js';
import type { CallSnapshot } from './snapshot.js';
import { isElapsed, waits } from './time.js';
import { must } from './must.js';
import { currentTrace, type CallSpan } from './propagation.js';
import { isStreamEnded } from './wire/call-stream.js';
import type { BranchResult } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import {
  AttachHeaderSchema,
  CallHeaderSchema,
  GetCallRequestSchema,
  type CallHeader,
  type TraceContext,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

/** How many times a call with a key is submitted in all, the first time and every one after a break before acceptance. */
const SUBMISSIONS = 4;

/** How long after the first submission of a call with a key it may still be submitted again, in milliseconds. */
const RESUBMISSION_WINDOW_MS = 60_000;

/** What a caller that joined a call holds: the handle it waits on, or how the call had already ended. */
export type Attachment =
  | { readonly running: true; readonly handle: CallHandle }
  | {
      readonly running: false;
      readonly completion: Completion;
      /** What a node that finished a broadcast sent: the branches before the final, and the ones the final lists. */
      readonly branches?: {
        readonly received: readonly BranchResult[];
        readonly listed: readonly BranchResult[];
      };
    };

/** What a step of a call answered: its value, or the failure the sdk ends the call with. */
export type Started<T> =
  { readonly ok: true; readonly value: T } | { readonly ok: false; readonly failure: Failure };

function ok<T>(value: T): Started<T> {
  return { ok: true, value };
}

function fail(interruption: Interruption): Started<never> {
  return { ok: false, failure: Failure.interrupted(interruption) };
}

/** Whether a failure says the submission never reached a node, because the sdk had no token to write it with. */
function neverWritten(failure: Failure): boolean {
  return failure.interruption?.kind === 'unauthenticated';
}

function brokenBefore(failure: Failure): StreamBroken | undefined {
  const { interruption } = failure;
  return interruption?.kind === 'before_accepted' && interruption.cause instanceof StreamBroken
    ? interruption.cause
    : undefined;
}

/** Whether the node may have admitted the call without telling the caller, in a way another submission may not meet again. */
function brokeBeforeAcceptance(failure: Failure): boolean {
  const cause = brokenBefore(failure);
  switch (cause?.kind) {
    case 'closed':
    case 'moved':
    case 'no_node_answered':
    case 'never_written':
      return true;
    case 'rpc':
      return cause.code === 'UNAVAILABLE';
    default:
      return false;
  }
}

function isNoAnswer(failure: Failure): boolean {
  return brokenBefore(failure)?.kind === 'no_node_answered';
}

/** The client a caller reaches Ostrel through for request-response calls. */
export class Client {
  readonly #gateway: Gateway;
  readonly #following: Following;

  constructor(gateway: Gateway, following: Following = 'result') {
    this.#gateway = gateway;
    this.#following = following;
  }

  /** This client, whose calls are followed as `following` says: for one result, or for the branches of a broadcast. */
  following(following: Following): Client {
    return new Client(this.#gateway, following);
  }

  /**
   * Submits the call and answers once Ostrel accepted it, or with how it ended before that. A call the node can
   * recognise again is submitted again, with the same key, after a break before acceptance, at most
   * {@link SUBMISSIONS} times and while the window of a minute is open; any other call is never submitted again.
   */
  start(call: PreparedCall): Promise<Started<CallHandle>> {
    return call.keyed ? this.#startKeyed(call) : this.#submit(call.header);
  }

  /** {@link Client.start} in the span of the call: the header carries the trace of the span, and the span learns how the start ended. */
  async startIn(span: CallSpan, call: PreparedCall): Promise<Started<CallHandle>> {
    const started = await this.start({
      ...call,
      header: create(CallHeaderSchema, { ...call.header, trace: span.trace() }),
    });
    if (started.ok) {
      span.accepted(started.value.callId);
    } else {
      span.failedWith(started.failure.code);
    }
    return started;
  }

  /** Joins a call another stream or another process started, which must be of `expectedOp` where that is named. */
  async attach(
    callId: string,
    options: { readonly expectedOp?: string; readonly timeoutMs?: number },
  ): Promise<Started<Attachment>> {
    const header = create(AttachHeaderSchema, {
      callId,
      expectedOp: options.expectedOp ?? '',
      timeout: options.timeoutMs === undefined ? undefined : durationOfMs(options.timeoutMs),
      trace: currentTrace(),
    });
    let opened: Opened;
    try {
      opened = await this.#gateway.attach(header, this.#following, this.#gateway.bounds.attemptMs);
    } catch (error) {
      return fail(must(error, isRpcFailed).onAttach());
    }
    return this.#joinedTo(opened, callId, header.trace);
  }

  /** Asks Ostrel to stop the call, for every party waiting on it, and answers where it stands afterwards. */
  cancel(callId: string, reason?: string): Promise<CallSnapshot> {
    return cancelCall(this.#gateway, { callId }, reason);
  }

  /** Asks Ostrel to stop the call that `key` names for `op`, in the scope of the identity this client acts as. */
  cancelByKey(op: string, key: string, reason?: string): Promise<CallSnapshot> {
    return cancelCall(this.#gateway, { op, key }, reason);
  }

  /** Where the call stands, without waiting on it. */
  callStatus(callId: string, includeResult: boolean): Promise<CallSnapshot> {
    return this.#gateway.callStatus(create(GetCallRequestSchema, { callId, includeResult }));
  }

  async #open(header: CallHeader, sendings?: Sendings): Promise<Started<Opened>> {
    try {
      return ok(await this.#gateway.invoke(header, this.#following, sendings));
    } catch (error) {
      return fail(must(error, isRpcFailed).beforeAccepted());
    }
  }

  async #submit(header: CallHeader): Promise<Started<CallHandle>> {
    const opened = await this.#open(header);
    return opened.ok ? this.#accepted(opened.value, header.trace) : opened;
  }

  /** The first frame of a stream, or why the stream carries none. */
  async #first<R>(
    opened: Opened,
    read: (stream: Opened['stream']) => Promise<R>,
  ): Promise<Started<R>> {
    try {
      return ok(await read(opened.stream));
    } catch (error) {
      const { ended } = must(error, isStreamEnded);
      return 'broken' in ended
        ? fail(Interruption.beforeAccepted(ended.broken))
        : fail(Interruption.protocol(ended.violation));
    }
  }

  /** The handle of the call a stream accepted, or how the call ended before that. */
  async #accepted(opened: Opened, trace: TraceContext | undefined): Promise<Started<CallHandle>> {
    const first = await this.#first(opened, readFrame);
    if (!first.ok) {
      return first;
    }
    const read = first.value;
    switch (read.kind) {
      case 'accepted':
        return ok(new CallHandle(this.#gateway, read.call, opened, trace, this.#following));
      case 'completed':
        return read.completion.kind === 'failed'
          ? { ok: false, failure: read.completion.failure }
          : fail(Interruption.protocol(ProtocolViolation.completedBeforeAccepted()));
      case 'progress':
        return fail(Interruption.protocol(ProtocolViolation.beforeAccepted('progress')));
      case 'branch':
        return fail(Interruption.protocol(ProtocolViolation.beforeAccepted('a branch result')));
    }
  }

  /** The first frame of a stream that was to join `callId`: the accepted call, or how the call had already ended. */
  async #joinedTo(
    opened: Opened,
    callId: string,
    trace: TraceContext | undefined,
  ): Promise<Started<Attachment>> {
    if (this.#following === 'branches') {
      return this.#joinedToBranches(opened, callId, trace);
    }
    const first = await this.#first(opened, readFrame);
    if (!first.ok) {
      return first;
    }
    const read = first.value;
    switch (read.kind) {
      case 'accepted':
        return read.call.callId === callId
          ? ok({
              running: true,
              handle: new CallHandle(this.#gateway, read.call, opened, trace, this.#following),
            })
          : fail(Interruption.protocol(ProtocolViolation.attachedAnotherCall(read.call.callId)));
      case 'completed':
        return ok({ running: false, completion: read.completion });
      case 'progress':
        return fail(Interruption.protocol(ProtocolViolation.beforeAccepted('progress')));
      case 'branch':
        return fail(Interruption.protocol(ProtocolViolation.beforeAccepted('a branch result')));
    }
  }

  /**
   * The first frames of a stream that was to join the broadcast `callId`: the accepted call, or how it had already
   * ended, which a node answers with the branches it owes a caller that follows them and the final frame.
   */
  async #joinedToBranches(
    opened: Opened,
    callId: string,
    trace: TraceContext | undefined,
  ): Promise<Started<Attachment>> {
    const received: BranchResult[] = [];
    for (;;) {
      const first = await this.#first(opened, readBroadcastFrame);
      if (!first.ok) {
        return first;
      }
      const read = first.value;
      switch (read.kind) {
        case 'accepted':
          if (received.length > 0) {
            return fail(Interruption.protocol(ProtocolViolation.acceptedAfterBranch()));
          }
          return read.call.callId === callId
            ? ok({
                running: true,
                handle: new CallHandle(this.#gateway, read.call, opened, trace, this.#following),
              })
            : fail(Interruption.protocol(ProtocolViolation.attachedAnotherCall(read.call.callId)));
        case 'decided':
          return ok({
            running: false,
            completion: read.completion,
            branches: { received, listed: read.branches },
          });
        case 'progress':
          return fail(Interruption.protocol(ProtocolViolation.beforeAccepted('progress')));
        case 'branch':
          if (received.some((seen) => seen.group === read.frame.group)) {
            return fail(Interruption.protocol(ProtocolViolation.branchRepeated(read.frame.group)));
          }
          received.push(read.frame);
          break;
      }
    }
  }

  /** One submission, given up on opening its stream when `windowMs` is over; nothing is answered then. */
  async #submitWithin(
    header: CallHeader,
    windowMs: number | undefined,
    sendings: Sendings,
  ): Promise<{ answered: Started<CallHandle>; generation: number | undefined } | undefined> {
    let opened: Started<Opened>;
    if (windowMs === undefined) {
      opened = await this.#open(header, sendings);
    } else {
      try {
        opened = await this.#gateway.time.timeout(waits.resubmissionWindow, windowMs, () =>
          this.#open(header, sendings),
        );
      } catch (error) {
        must(error, isElapsed);
        return undefined;
      }
    }
    return opened.ok
      ? {
          answered: await this.#accepted(opened.value, header.trace),
          generation: opened.value.generation,
        }
      : { answered: opened, generation: undefined };
  }

  async #startKeyed(call: PreparedCall): Promise<Started<CallHandle>> {
    const sendings = new Sendings();
    const answered = await this.#submitKeyed(call, sendings);
    return !answered.ok && sendings.mayHaveBeenWritten
      ? { ok: false, failure: answered.failure.withoutProofOfNothingWritten() }
      : answered;
  }

  /** Every bound is measured on the monotonic clock from the first submission. */
  async #submitKeyed(call: PreparedCall, sendings: Sendings): Promise<Started<CallHandle>> {
    const gateway = this.#gateway;
    const { time } = gateway;
    const started = time.now();
    const deadline = call.timeoutMs === undefined ? undefined : started + call.timeoutMs;
    const windowCloses = started + RESUBMISSION_WINDOW_MS;
    let failures = 0;
    let lastBreak: Failure | undefined;
    for (;;) {
      const left = deadline === undefined ? undefined : leftMs(deadline, time.now());
      if (deadline !== undefined && left === undefined) {
        return fail(Interruption.deadlinePassed());
      }
      const header =
        failures > 0 && left !== undefined ? withTimeout(call.header, left) : call.header;
      const windowMs = failures > 0 ? Math.max(0, windowCloses - time.now()) : undefined;
      let submitted;
      try {
        submitted =
          left === undefined
            ? await this.#submitWithin(header, windowMs, sendings)
            : await time.timeout(waits.callDeadline, left, () =>
                this.#submitWithin(header, windowMs, sendings),
              );
      } catch (error) {
        must(error, isElapsed);
        return fail(Interruption.deadlinePassed());
      }
      if (submitted === undefined) {
        return lastBreak === undefined
          ? fail(Interruption.deadlinePassed())
          : { ok: false, failure: lastBreak };
      }
      const { answered, generation } = submitted;
      failures += 1;
      if (answered.ok) {
        return answered;
      }
      const { failure } = answered;
      if (failures < SUBMISSIONS && brokeBeforeAcceptance(failure)) {
        if (!isNoAnswer(failure)) {
          gateway.abandonConnection(generation);
        }
        const wait = gateway.backoff.after(failures);
        const ends = Math.min(deadline ?? Infinity, windowCloses);
        if (time.now() + wait >= ends) {
          await time.sleepUntil(waits.resubmissionBackoff, ends);
        } else {
          await time.sleep(waits.resubmissionBackoff, wait);
        }
        const now = time.now();
        if (deadline !== undefined && now >= deadline) {
          return fail(Interruption.deadlinePassed());
        }
        if (now >= windowCloses) {
          return answered;
        }
        lastBreak = failure;
      } else if (neverWritten(failure)) {
        return lastBreak === undefined ? answered : { ok: false, failure: lastBreak };
      } else {
        return answered;
      }
    }
  }
}
