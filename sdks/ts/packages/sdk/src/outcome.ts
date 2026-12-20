import {
  executedFromWire,
  outcomeCodeFromWire,
  rejectReasonFromWire,
  type Executed,
  type OutcomeCode,
  type RejectReason,
} from './codes.js';
import type { CallFailure, InterruptionInfo, OstrelFailure, QuotaLimit } from './result.js';
import type { RpcCode } from './wire/grpc.js';
import type { AppError, Final, Outcome } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { OutcomeCode as WireOutcomeCode } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

export const INVALID_RESPONSE = 'INVALID_RESPONSE';
export const UNDECLARED_ERROR = 'UNDECLARED_ERROR';

export type FrameKind =
  | 'an accepted call'
  | 'an item'
  | 'credits'
  | 'progress'
  | 'a branch result'
  | 'a final frame'
  | 'a moved call'
  | 'a keepalive';

/** Why a call's stream carries no more frames, with no outcome of the call on it. */
export class StreamBroken extends Error {
  override readonly name = 'StreamBroken';

  private constructor(
    readonly kind:
      'rpc' | 'never_written' | 'no_node_answered' | 'closed' | 'silent' | 'moved' | 'abandoned',
    message: string,
    readonly code: RpcCode | undefined,
  ) {
    super(message);
  }

  static rpc(code: RpcCode, message: string): StreamBroken {
    return new StreamBroken('rpc', `the gateway ended the call's stream ${code}: ${message}`, code);
  }

  /** Every sending of the call was proven never written, so no node can have run it. */
  static neverWritten(message: string): StreamBroken {
    return new StreamBroken(
      'never_written',
      `no sending of the call reached a node: ${message}`,
      undefined,
    );
  }

  static noNodeAnswered(): StreamBroken {
    return new StreamBroken(
      'no_node_answered',
      'no node answered within the time an attempt is given',
      undefined,
    );
  }

  static closed(): StreamBroken {
    return new StreamBroken(
      'closed',
      "the gateway closed the call's stream without a final frame",
      undefined,
    );
  }

  static silent(withoutAFrameMs: number): StreamBroken {
    return new StreamBroken(
      'silent',
      `the call's stream carried no frame for ${String(Math.floor(withoutAFrameMs / 1000))}s, so the gateway serving it is gone`,
      undefined,
    );
  }

  static abandoned(): StreamBroken {
    return new StreamBroken(
      'abandoned',
      "the caller stopped reading the call's stream, which the node reads as the caller leaving",
      undefined,
    );
  }

  static moved(reason: string): StreamBroken {
    return new StreamBroken(
      'moved',
      `the node serving the call moved it elsewhere: ${reason}`,
      undefined,
    );
  }
}

/** How the gateway's frames fail to form a call a caller can follow. */
export class ProtocolViolation extends Error {
  override readonly name = 'ProtocolViolation';

  private constructor(
    readonly kind: string,
    message: string,
  ) {
    super(message);
  }

  static emptyFrame(): ProtocolViolation {
    return new ProtocolViolation(
      'empty_frame',
      "a server frame of the call's stream carries no frame",
    );
  }

  static unexpectedFrame(frame: FrameKind): ProtocolViolation {
    return new ProtocolViolation(
      'unexpected_frame',
      `the call's stream carried ${frame}, which a call of its kind is never sent`,
    );
  }

  static beforeAccepted(frame: FrameKind): ProtocolViolation {
    return new ProtocolViolation(
      'before_accepted',
      `the call's stream carried ${frame} before Ostrel accepted the call`,
    );
  }

  static progressOutOfRange(percent: number): ProtocolViolation {
    return new ProtocolViolation(
      'progress_out_of_range',
      `the call reports progress of ${String(percent)} percent, which is more than a hundred`,
    );
  }

  static acceptedTwice(): ProtocolViolation {
    return new ProtocolViolation('accepted_twice', 'the gateway accepted the call twice');
  }

  static acceptedAfterBranch(): ProtocolViolation {
    return new ProtocolViolation(
      'accepted_after_branch',
      'the gateway accepted the call after it sent a branch of it',
    );
  }

  static attachedAnotherCall(callId: string): ProtocolViolation {
    return new ProtocolViolation(
      'attached_another_call',
      `the gateway attached the caller to \`${callId}\`, which is another call`,
    );
  }

  static completedBeforeAccepted(): ProtocolViolation {
    return new ProtocolViolation(
      'completed_before_accepted',
      "the call's stream completed the call before Ostrel accepted it",
    );
  }

  static acceptedNotACallId(callId: string): ProtocolViolation {
    return new ProtocolViolation(
      'accepted_not_a_call_id',
      `the call \`${callId}\` the gateway accepted is no call id`,
    );
  }

  static acceptedWithoutDeadline(): ProtocolViolation {
    return new ProtocolViolation(
      'accepted_without_deadline',
      'the call the gateway accepted carries no deadline',
    );
  }

  static acceptedDeadlineNotATime(): ProtocolViolation {
    return new ProtocolViolation(
      'accepted_deadline_not_a_time',
      'the deadline of the call the gateway accepted is no point in time',
    );
  }

  static finalWithoutOutcome(): ProtocolViolation {
    return new ProtocolViolation('final_without_outcome', 'its final frame carries no outcome');
  }

  static appErrorWithoutError(): ProtocolViolation {
    return new ProtocolViolation(
      'app_error_without_error',
      'its final frame reports an error the op declares and no error',
    );
  }

  static outcomeUnreadable(): ProtocolViolation {
    return new ProtocolViolation(
      'outcome_unreadable',
      'its final frame reports an outcome this sdk cannot read',
    );
  }

  static statusCallNotACallId(callId: string): ProtocolViolation {
    return new ProtocolViolation(
      'status_call_not_a_call_id',
      `the gateway reports the status of a call whose id \`${callId}\` is no call id`,
    );
  }

  static statusOpNotAnOpId(op: string): ProtocolViolation {
    return new ProtocolViolation(
      'status_op_not_an_op_id',
      `the call \`${op}\` the gateway reports the status of is of no op id`,
    );
  }

  static statusDeadlineNotATime(): ProtocolViolation {
    return new ProtocolViolation(
      'status_deadline_not_a_time',
      'the deadline of the call the gateway reports the status of is no point in time',
    );
  }

  static payloadOnAStreamEnd(): ProtocolViolation {
    return new ProtocolViolation(
      'payload_on_a_stream_end',
      'a call that answers in items ended OK with a payload, which it never carries',
    );
  }

  static branchRepeated(group: string): ProtocolViolation {
    return new ProtocolViolation(
      'branch_repeated',
      `the branch of \`${group}\` came twice on one stream`,
    );
  }

  static branchChanged(group: string): ProtocolViolation {
    return new ProtocolViolation(
      'branch_changed',
      `the branch of \`${group}\` came again with another outcome`,
    );
  }

  static branchNotInFinal(group: string): ProtocolViolation {
    return new ProtocolViolation(
      'branch_not_in_final',
      `the branch of \`${group}\` was sent, and the decision of the call does not list it`,
    );
  }

  static branchDiffersFromFinal(group: string): ProtocolViolation {
    return new ProtocolViolation(
      'branch_differs_from_final',
      `the branch of \`${group}\` was sent as another outcome than the decision of the call lists`,
    );
  }

  static branchWithoutOutcome(group: string): ProtocolViolation {
    return new ProtocolViolation(
      'branch_without_outcome',
      `the branch of \`${group}\` carries no outcome`,
    );
  }

  static statusStateUnreadable(): ProtocolViolation {
    return new ProtocolViolation(
      'status_state_unreadable',
      'the gateway reports a call in a state this sdk cannot read',
    );
  }
}

type InterruptionKind =
  | 'before_accepted'
  | 'reattach'
  | 'deadline_passed'
  | 'protocol'
  | 'unauthenticated'
  | 'attach_unauthenticated'
  | 'invalid_request'
  | 'stream_lost'
  | 'unreadable_response'
  | 'undeclared_error';

function causeOf(cause: Error | string): Error {
  return typeof cause === 'string' ? new Error(cause) : cause;
}

/** What the sdk stood in for: the final frame the gateway never sent, or the call or result it could not pass on. */
export class Interruption extends Error {
  override readonly name = 'Interruption';

  private constructor(
    readonly kind: InterruptionKind,
    message: string,
    cause: Error | undefined,
    /** The execution a response or an error the sdk could not read carried. */
    readonly executed: Executed | undefined,
  ) {
    super(message, cause === undefined ? undefined : { cause });
  }

  static beforeAccepted(cause: StreamBroken): Interruption {
    return new Interruption(
      'before_accepted',
      cause.kind === 'never_written'
        ? 'the call could not be sent to a node'
        : "the call's stream broke before Ostrel accepted the call, which may have admitted it already",
      cause,
      undefined,
    );
  }

  static reattach(cause: StreamBroken): Interruption {
    return new Interruption(
      'reattach',
      'the sdk could not re-attach to the accepted call',
      cause,
      undefined,
    );
  }

  static deadlinePassed(): Interruption {
    return new Interruption(
      'deadline_passed',
      "the call's deadline passed while the sdk was re-attaching to it",
      undefined,
      undefined,
    );
  }

  static protocol(cause: ProtocolViolation): Interruption {
    return new Interruption('protocol', 'the gateway broke the call protocol', cause, undefined);
  }

  static unauthenticated(cause: Error | string): Interruption {
    return new Interruption(
      'unauthenticated',
      'the caller has no access token',
      causeOf(cause),
      undefined,
    );
  }

  /** A caller that has no token cannot attach to a call Ostrel accepted, so what the call did stays unknown. */
  static attachUnauthenticated(cause: Error | string): Interruption {
    return new Interruption(
      'attach_unauthenticated',
      'the sdk could not attach to the accepted call: the caller has no access token',
      causeOf(cause),
      undefined,
    );
  }

  static invalidRequest(detail: string): Interruption {
    return new Interruption(
      'invalid_request',
      `the sdk refused the request before sending it: ${detail}`,
      undefined,
      undefined,
    );
  }

  static streamLost(cause: StreamBroken): Interruption {
    return new Interruption(
      'stream_lost',
      "the call's stream broke, and a streaming call is never recovered",
      cause,
      undefined,
    );
  }

  static unreadableResponse(reason: string, executed: Executed): Interruption {
    return new Interruption(
      'unreadable_response',
      `the result the responder sent cannot be read: ${reason}`,
      undefined,
      executed,
    );
  }

  static undeclaredError(typeName: string, executed: Executed): Interruption {
    return new Interruption(
      'undeclared_error',
      `the responder reported \`${typeName}\`, which the op does not declare`,
      undefined,
      executed,
    );
  }
}

export interface FailureFields {
  readonly code: OutcomeCode;
  readonly executed: Executed;
  readonly rejectReason: RejectReason | undefined;
  readonly detail: string;
  readonly detailCode: string;
  readonly attempts: number;
  readonly retryAfterMs: number | undefined;
  readonly quotaLimit: QuotaLimit | undefined;
  readonly interruption: Interruption | undefined;
}

function durationMs(
  duration: { readonly seconds: bigint; readonly nanos: number } | undefined,
): number | undefined {
  return duration === undefined
    ? undefined
    : Number(duration.seconds) * 1000 + duration.nanos / 1_000_000;
}

function neverWrittenCause(interruption: Interruption): boolean {
  return (
    interruption.kind === 'before_accepted' &&
    interruption.cause instanceof StreamBroken &&
    interruption.cause.kind === 'never_written'
  );
}

function flattened(error: Error): string {
  const messages: string[] = [];
  for (let level: unknown = error; level instanceof Error; level = level.cause) {
    messages.push(level.message);
  }
  return messages.join(': ');
}

/** How a call ended without a response: the outcome it carries, and what the sdk stood in for Ostrel with. */
export class Failure implements FailureFields {
  readonly code: OutcomeCode;
  readonly executed: Executed;
  readonly rejectReason: RejectReason | undefined;
  readonly detail: string;
  readonly detailCode: string;
  readonly attempts: number;
  readonly retryAfterMs: number | undefined;
  readonly quotaLimit: QuotaLimit | undefined;
  readonly interruption: Interruption | undefined;

  private constructor(fields: FailureFields) {
    this.code = fields.code;
    this.executed = fields.executed;
    this.rejectReason = fields.rejectReason;
    this.detail = fields.detail;
    this.detailCode = fields.detailCode;
    this.attempts = fields.attempts;
    this.retryAfterMs = fields.retryAfterMs;
    this.quotaLimit = fields.quotaLimit;
    this.interruption = fields.interruption;
  }

  /** The failure an outcome of a final frame says. */
  static ofOutcome(code: OutcomeCode, outcome: Outcome): Failure {
    return new Failure({
      code,
      executed: executedFromWire(outcome.executed),
      rejectReason: rejectReasonFromWire(outcome.rejectReason),
      detail: outcome.detail,
      detailCode: outcome.detailCode,
      attempts: outcome.attempts,
      retryAfterMs: durationMs(outcome.retryAfter),
      quotaLimit:
        outcome.quotaLimit === undefined
          ? undefined
          : {
              quota: outcome.quotaLimit.quota,
              limit: outcome.quotaLimit.limit,
              windowMs: durationMs(outcome.quotaLimit.window),
            },
      interruption: undefined,
    });
  }

  /** The one home of what a caller may conclude from each interruption, the execution above all. */
  static interrupted(interruption: Interruption): Failure {
    const [code, executed, rejectReason, detailCode]: readonly [
      OutcomeCode,
      Executed,
      RejectReason | undefined,
      string,
    ] = Failure.#readInterruption(interruption);
    return new Failure({
      code,
      executed,
      rejectReason,
      detail: flattened(interruption),
      detailCode,
      attempts: 0,
      retryAfterMs: undefined,
      quotaLimit: undefined,
      interruption,
    });
  }

  /** This failure, unless it claims that no sending reached a node as an earlier submission that may have been written does not allow. */
  withoutProofOfNothingWritten(): Failure {
    const { interruption } = this;
    if (interruption === undefined || !neverWrittenCause(interruption)) {
      return this;
    }
    const cause = interruption.cause as StreamBroken;
    return Failure.interrupted(
      Interruption.beforeAccepted(
        StreamBroken.rpc('UNAVAILABLE', cause.message.slice(cause.message.indexOf(': ') + 2)),
      ),
    );
  }

  static #readInterruption(
    interruption: Interruption,
  ): readonly [OutcomeCode, Executed, RejectReason | undefined, string] {
    switch (interruption.kind) {
      case 'before_accepted':
        return ['UNAVAILABLE', neverWrittenCause(interruption) ? 'no' : 'unknown', undefined, ''];
      case 'reattach':
      case 'attach_unauthenticated':
        return ['UNAVAILABLE', 'unknown', undefined, ''];
      case 'stream_lost':
        return ['STREAM_INTERRUPTED', 'unknown', undefined, ''];
      case 'deadline_passed':
        return ['DEADLINE_EXCEEDED', 'unknown', undefined, ''];
      case 'protocol':
        return ['INTERNAL', 'unknown', undefined, ''];
      case 'unauthenticated':
        return ['REJECTED', 'no', 'UNAUTHENTICATED', ''];
      case 'invalid_request':
        return ['REJECTED', 'no', 'INVALID_ARGUMENT', ''];
      case 'unreadable_response':
        return ['INTERNAL', interruption.executed ?? 'unspecified', undefined, INVALID_RESPONSE];
      case 'undeclared_error':
        return [
          'RESPONDER_FAILED',
          interruption.executed ?? 'unspecified',
          undefined,
          UNDECLARED_ERROR,
        ];
    }
  }
}

/** Whether the error is the refusal or break the sdk ends a call with. */
export function isInterruption(error: unknown): error is Interruption {
  return error instanceof Interruption;
}

/** An error an op declares, as the responder reported it. */
export interface DeclaredError {
  readonly typeName: string;
  readonly payload: Uint8Array;
  readonly retryable: boolean;
  readonly message: string;
  readonly executed: Executed;
}

/** How a request-response call ended. */
export type Completion =
  | { readonly kind: 'response'; readonly payload: Uint8Array; readonly executed: Executed }
  | { readonly kind: 'declared'; readonly error: DeclaredError }
  | { readonly kind: 'failed'; readonly failure: Failure };

function violated(violation: ProtocolViolation): Completion {
  return { kind: 'failed', failure: Failure.interrupted(Interruption.protocol(violation)) };
}

function declaredOf(error: AppError, executed: Executed): DeclaredError {
  return {
    typeName: error.type,
    payload: error.payload,
    retryable: error.retryable,
    message: error.message,
    executed,
  };
}

/** What the final frame of a call stream says the call ended with: the one home of the reading. */
export function completionOfFinal(frame: Final): Completion {
  const { outcome } = frame;
  if (outcome === undefined) {
    return violated(ProtocolViolation.finalWithoutOutcome());
  }
  const code = outcomeCodeFromWire(outcome.code);
  if (code === undefined) {
    return violated(ProtocolViolation.outcomeUnreadable());
  }
  const executed = executedFromWire(outcome.executed);
  if (outcome.code === WireOutcomeCode.OK) {
    return { kind: 'response', payload: frame.payload, executed };
  }
  if (outcome.code === WireOutcomeCode.APP_ERROR) {
    return outcome.appError === undefined
      ? violated(ProtocolViolation.appErrorWithoutError())
      : { kind: 'declared', error: declaredOf(outcome.appError, executed) };
  }
  return { kind: 'failed', failure: Failure.ofOutcome(code, outcome) };
}

/** The failure of a call as a caller reads it. */
export function failureOfCompletion(failure: Failure): OstrelFailure {
  return {
    kind: 'ostrel',
    code: failure.code,
    executed: failure.executed,
    rejectReason: failure.rejectReason,
    detail: failure.detail === '' ? undefined : failure.detail,
    detailCode: failure.detailCode === '' ? undefined : failure.detailCode,
    attempts: failure.attempts,
    retryAfterMs: failure.retryAfterMs,
    quotaLimit: failure.quotaLimit,
    interruption: interruptionInfo(failure.interruption),
  };
}

function interruptionInfo(interruption: Interruption | undefined): InterruptionInfo | undefined {
  if (interruption === undefined) {
    return undefined;
  }
  const { cause } = interruption;
  return {
    kind: interruption.kind,
    cause:
      cause instanceof StreamBroken
        ? { kind: cause.kind, code: cause.code }
        : cause instanceof ProtocolViolation
          ? { kind: cause.kind, code: undefined }
          : undefined,
  };
}

/** What a call throws where its caller asked for that: the failure, which is its `failure`. */
export class OstrelCallError<E = unknown> extends Error {
  override readonly name = 'OstrelCallError';

  constructor(readonly failure: CallFailure<E>) {
    super(OstrelCallError.#say(failure));
  }

  static #say(failure: CallFailure<unknown>): string {
    if (failure.kind === 'declared') {
      return failure.message === undefined || failure.message === ''
        ? 'the op reported an error it declares'
        : `the op reported an error it declares: ${failure.message}`;
    }
    const said = `the call ended ${failure.code}, executed ${failure.executed.toUpperCase()}`;
    return failure.detail === undefined ? said : `${said}: ${failure.detail}`;
  }
}
