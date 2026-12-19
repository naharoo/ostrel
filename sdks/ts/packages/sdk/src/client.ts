import { create } from '@bufbuild/protobuf';

import { withTimeout, RpcFailed, type Gateway, type Opened } from './wire/gateway.js';
import type { PreparedCall } from './call.js';
import { readFrame } from './conversation.js';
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
import { Elapsed, waits } from './time.js';
import { StreamEnded } from './wire/call-stream.js';
import {
  AttachHeaderSchema,
  GetCallRequestSchema,
  type CallHeader,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

/** How many times a call with a key is submitted in all, the first time and every one after a break before acceptance. */
const SUBMISSIONS = 4;

/** How long after the first submission of a call with a key it may still be submitted again, in milliseconds. */
const RESUBMISSION_WINDOW_MS = 60_000;

/** What a caller that joined a call holds: the handle it waits on, or how the call had already ended. */
export type Attachment =
  | { readonly running: true; readonly handle: CallHandle }
  | { readonly running: false; readonly completion: Completion };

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

function isNeverWrittenCause(failure: Failure): boolean {
  return brokenBefore(failure)?.kind === 'never_written';
}

function isNoAnswer(failure: Failure): boolean {
  return brokenBefore(failure)?.kind === 'no_node_answered';
}

/** The client a caller reaches Ostrel through for request-response calls. */
export class Client {
  readonly #gateway: Gateway;

  constructor(gateway: Gateway) {
    this.#gateway = gateway;
  }

  /**
   * Submits the call and answers once Ostrel accepted it, or with how it ended before that. A call the node can
   * recognise again is submitted again, with the same key, after a break before acceptance, at most
   * {@link SUBMISSIONS} times and while the window of a minute is open; any other call is never submitted again.
   */
  start(call: PreparedCall): Promise<Started<Attachment>> {
    return call.keyed ? this.#startKeyed(call) : this.#submit(call.header);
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
    });
    let opened: Opened;
    try {
      opened = await this.#gateway.attach(header, 'result', this.#gateway.bounds.attemptMs);
    } catch (error) {
      if (error instanceof RpcFailed) {
        return fail(error.onAttach());
      }
      throw error;
    }
    return this.#joined(opened, callId);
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

  async #open(header: CallHeader): Promise<Started<Opened>> {
    try {
      return ok(await this.#gateway.invoke(header, 'result'));
    } catch (error) {
      if (error instanceof RpcFailed) {
        return fail(error.beforeAccepted());
      }
      throw error;
    }
  }

  async #submit(header: CallHeader): Promise<Started<Attachment>> {
    const opened = await this.#open(header);
    return opened.ok ? this.#joined(opened.value) : opened;
  }

  /** The first frame of a stream that was to join a call: the accepted call, or how the call had already ended. */
  async #joined(opened: Opened, joining?: string): Promise<Started<Attachment>> {
    try {
      const read = await readFrame(opened.stream);
      switch (read.kind) {
        case 'accepted':
          return joining !== undefined && read.call.callId !== joining
            ? fail(Interruption.protocol(ProtocolViolation.attachedAnotherCall(read.call.callId)))
            : ok({
                running: true,
                handle: new CallHandle(this.#gateway, read.call, opened),
              });
        case 'completed':
          return read.completion.kind === 'failed' || joining !== undefined
            ? ok({ running: false, completion: read.completion })
            : fail(Interruption.protocol(ProtocolViolation.completedBeforeAccepted()));
        case 'progress':
          return fail(Interruption.protocol(ProtocolViolation.beforeAccepted('progress')));
        case 'branch':
          return fail(Interruption.protocol(ProtocolViolation.beforeAccepted('a branch result')));
      }
    } catch (error) {
      if (error instanceof StreamEnded) {
        return 'broken' in error.ended
          ? fail(Interruption.beforeAccepted(error.ended.broken))
          : fail(Interruption.protocol(error.ended.violation));
      }
      throw error;
    }
  }

  /** One submission, given up on opening its stream when `windowMs` is over; nothing is answered then. */
  async #submitWithin(
    header: CallHeader,
    windowMs: number | undefined,
  ): Promise<{ answered: Started<Attachment>; generation: number | undefined } | undefined> {
    let opened: Started<Opened>;
    if (windowMs === undefined) {
      opened = await this.#open(header);
    } else {
      try {
        opened = await this.#gateway.time.timeout(waits.resubmissionWindow, windowMs, () =>
          this.#open(header),
        );
      } catch (error) {
        if (error instanceof Elapsed) {
          return undefined;
        }
        throw error;
      }
    }
    return opened.ok
      ? { answered: await this.#joined(opened.value), generation: opened.value.generation }
      : { answered: opened, generation: undefined };
  }

  async #startKeyed(call: PreparedCall): Promise<Started<Attachment>> {
    const submission = { mayHaveBeenWritten: false };
    const answered = await this.#submitKeyed(call, submission);
    return !answered.ok && submission.mayHaveBeenWritten
      ? { ok: false, failure: answered.failure.withoutProofOfNothingWritten() }
      : answered;
  }

  /** Every bound is measured on the monotonic clock from the first submission. */
  async #submitKeyed(
    call: PreparedCall,
    submission: { mayHaveBeenWritten: boolean },
  ): Promise<Started<Attachment>> {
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
            ? await this.#submitWithin(header, windowMs)
            : await time.timeout(waits.callDeadline, left, () =>
                this.#submitWithin(header, windowMs),
              );
      } catch (error) {
        if (error instanceof Elapsed) {
          return fail(Interruption.deadlinePassed());
        }
        throw error;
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
        submission.mayHaveBeenWritten ||= !isNeverWrittenCause(failure);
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
