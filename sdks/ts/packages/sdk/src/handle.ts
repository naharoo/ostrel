import { create } from '@bufbuild/protobuf';

import { StreamEnded, isStreamEnded, type CallStream } from './wire/call-stream.js';
import { readFrame, type AcceptedCall, type ProgressReport } from './conversation.js';
import { readBroadcastFrame } from './stream-read.js';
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
import { isTransient } from './wire/grpc.js';
import {
  AttachHeaderSchema,
  CancelRequestSchema,
  type BranchResult,
  type TraceContext,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import {
  RpcFailed,
  isRpcFailed,
  type Following,
  type Gateway,
  type Opened,
} from './wire/gateway.js';

const MAX_REASON_CHARACTERS = 256;

/** The reason of a cancel as the gateway keeps it, or a {@link RangeError} where it is too long to be kept. */
export function cancelReasonOf(reason: string): string {
  const characters = Array.from(reason).length;
  if (characters > MAX_REASON_CHARACTERS) {
    throw new RangeError(
      `a cancel reason has ${String(characters)} characters, more than ${String(MAX_REASON_CHARACTERS)}`,
    );
  }
  return reason;
}

/** Asks Ostrel to stop the call, for every party waiting on it, and answers where it stands afterwards. */
export async function cancelCall(
  gateway: Gateway,
  selector: { readonly callId: string } | { readonly op: string; readonly key: string },
  reason: string | undefined,
): Promise<CallSnapshot> {
  const kept = cancelReasonOf(reason ?? '');
  return await gateway.cancel(
    create(CancelRequestSchema, {
      selector:
        'callId' in selector
          ? { case: 'callId', value: selector.callId }
          : { case: 'key', value: { op: selector.op, idempotencyKey: selector.key } },
      reason: kept,
    }),
  );
}

interface Attachment {
  readonly stream: CallStream;
  accepted: boolean;
}

function failed(interruption: Interruption): Completion {
  return { kind: 'failed', failure: Failure.interrupted(interruption) };
}

/** The wall-clock time a call has left, in whole microseconds, or nothing once none is left. */
export function leftMs(deadlineMs: number, nowMs: number): number | undefined {
  const micros = Math.floor((deadlineMs - nowMs) * 1000);
  return micros > 0 ? micros / 1000 : undefined;
}

type Retry =
  { readonly again: true } | { readonly again: false; readonly interruption: Interruption };

const AGAIN: Retry = { again: true };

/** Whether a re-attach the gateway answered like this is worth another try, or ends the call as the interruption. */
export function retryOf(failure: RpcFailed): Retry {
  const { failure: why } = failure;
  switch (why.kind) {
    case 'no_node_answered':
    case 'unwritten':
      return AGAIN;
    case 'refused':
      return isTransient(why.code)
        ? AGAIN
        : {
            again: false,
            interruption: Interruption.reattach(StreamBroken.rpc(why.code, why.status)),
          };
    case 'no_token':
      return { again: false, interruption: Interruption.attachUnauthenticated(why.cause) };
    case 'violated':
      return { again: false, interruption: Interruption.protocol(why.violation) };
  }
}

/** What following a broadcast came to next: a branch, the decision of the call, or the end the sdk gave it. */
export type BroadcastStep =
  | { readonly kind: 'branch'; readonly frame: BranchResult; readonly stream: number }
  | {
      readonly kind: 'decided';
      readonly completion: Completion;
      readonly listed: readonly BranchResult[];
    }
  | { readonly kind: 'ended'; readonly completion: Completion };

/** A call Ostrel accepted: waiting for how it ends, re-attaching while its deadline leaves room, cancelling it and stopping to wait. */
export class CallHandle {
  readonly #gateway: Gateway;
  readonly #call: AcceptedCall;
  readonly #following: Following;
  #open: Attachment | undefined;
  /** The trace the call was made in, which every re-attach carries whatever the application is in by then. */
  readonly #trace: TraceContext | undefined;
  #failures = 0;
  /** How many streams the call was read on, the one it was accepted on included. */
  #streams = 1;
  #lastReported: ProgressReport | undefined;

  constructor(
    gateway: Gateway,
    call: AcceptedCall,
    opened: Opened,
    trace: TraceContext | undefined,
    following: Following = 'result',
  ) {
    this.#gateway = gateway;
    this.#trace = trace;
    this.#call = call;
    this.#following = following;
    this.#open = { stream: opened.stream, accepted: true };
  }

  get callId(): string {
    return this.#call.callId;
  }

  get deadlineMs(): number {
    return this.#call.deadlineMs;
  }

  get attached(): boolean {
    return this.#call.attached;
  }

  get deprecated(): boolean {
    return this.#call.deprecated;
  }

  /**
   * How the call ends, re-attaching through whatever breaks the stream for as long as the call's deadline leaves
   * room. `onProgress` is handed each report the responder makes, a repeat of the last one once.
   */
  result(onProgress?: (report: ProgressReport) => void): Promise<Completion> {
    return this.#advance(
      (attachment) => this.#follow(attachment, onProgress),
      (completion) => completion,
    );
  }

  /**
   * The next branch of a broadcast, or how it was decided, or how the sdk ended it, re-attaching through whatever
   * breaks the stream as {@link CallHandle.result} does.
   */
  nextBroadcastStep(onProgress?: (report: ProgressReport) => void): Promise<BroadcastStep> {
    return this.#advance(
      (attachment) => this.#followBranches(attachment, onProgress),
      (completion) => ({ kind: 'ended', completion }),
    );
  }

  async #advance<T>(
    follow: (attachment: Attachment) => Promise<T>,
    endedAs: (completion: Completion) => T,
  ): Promise<T> {
    for (;;) {
      if (this.#open !== undefined) {
        try {
          return await follow(this.#open);
        } catch (error) {
          const { ended } = must(error, isStreamEnded);
          if ('violation' in ended) {
            return endedAs(failed(Interruption.protocol(ended.violation)));
          }
          this.#open = undefined;
        }
      }
      this.#failures += 1;
      const ended = await this.#reAttach();
      if (ended !== undefined) {
        return endedAs(ended);
      }
    }
  }

  /** Asks Ostrel to stop the call, and answers where it stands afterwards. */
  cancel(reason?: string): Promise<CallSnapshot> {
    return cancelCall(this.#gateway, { callId: this.#call.callId }, reason);
  }

  /** Tells the gateway this caller stops waiting, which leaves the call running. */
  async detach(): Promise<void> {
    if (this.#open !== undefined) {
      await this.#open.stream.detach();
    }
  }

  async #follow(
    attachment: Attachment,
    onProgress: ((report: ProgressReport) => void) | undefined,
  ): Promise<Completion> {
    for (;;) {
      const read = await readFrame(attachment.stream);
      switch (read.kind) {
        case 'progress':
          this.#deliver(read.report, onProgress);
          break;
        case 'accepted':
          this.#accept(attachment, read.call.callId);
          break;
        case 'branch':
          throw new StreamEnded({
            violation: ProtocolViolation.unexpectedFrame('a branch result'),
          });
        case 'completed':
          return read.completion;
      }
    }
  }

  async #followBranches(
    attachment: Attachment,
    onProgress: ((report: ProgressReport) => void) | undefined,
  ): Promise<BroadcastStep> {
    for (;;) {
      const read = await readBroadcastFrame(attachment.stream);
      switch (read.kind) {
        case 'progress':
          this.#deliver(read.report, onProgress);
          break;
        case 'accepted':
          this.#accept(attachment, read.call.callId);
          break;
        case 'branch':
          return { kind: 'branch', frame: read.frame, stream: this.#streams };
        case 'decided':
          return { kind: 'decided', completion: read.completion, listed: read.branches };
      }
    }
  }

  /** An `Attach` stream carries an `Accepted` of its own first; any other is the gateway breaking the protocol. */
  #accept(attachment: Attachment, callId: string): void {
    if (attachment.accepted) {
      throw new StreamEnded({ violation: ProtocolViolation.acceptedTwice() });
    }
    if (callId !== this.#call.callId) {
      throw new StreamEnded({ violation: ProtocolViolation.attachedAnotherCall(callId) });
    }
    attachment.accepted = true;
  }

  #deliver(
    report: ProgressReport,
    onProgress: ((report: ProgressReport) => void) | undefined,
  ): void {
    const last = this.#lastReported;
    if (
      last !== undefined &&
      last.percent === report.percent &&
      last.message === report.message &&
      last.atMs === report.atMs
    ) {
      return;
    }
    this.#lastReported = report;
    onProgress?.(report);
  }

  /** One attempt to attach again: how the call ended if that ends it, and nothing where the call is followed on. */
  async #reAttach(): Promise<Completion | undefined> {
    const gateway = this.#gateway;
    const { time } = gateway;
    const passed = failed(Interruption.deadlinePassed());
    const first = leftMs(this.#call.deadlineMs, gateway.wallMs());
    if (first === undefined) {
      return passed;
    }
    await time.sleep(waits.reattachBackoff, Math.min(gateway.backoff.after(this.#failures), first));
    const left = leftMs(this.#call.deadlineMs, gateway.wallMs());
    if (left === undefined) {
      return passed;
    }
    const header = create(AttachHeaderSchema, {
      callId: this.#call.callId,
      timeout: durationOfMs(left),
      trace: this.#trace,
    });
    try {
      const opened = await time.timeout(waits.reattachDeadline, left, async () => {
        await gateway.holdToken();
        return gateway.attach(
          header,
          this.#following,
          gateway.bounds.attemptMs,
          waits.reattachAttempt,
        );
      });
      this.#open = { stream: opened.stream, accepted: false };
      this.#streams += 1;
      return undefined;
    } catch (error) {
      if (isElapsed(error)) {
        return passed;
      }
      const retry = retryOf(must(error, isRpcFailed));
      return retry.again ? undefined : failed(retry.interruption);
    }
  }
}
