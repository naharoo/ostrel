package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Outcome;
import java.time.Duration;
import java.util.Optional;

/**
 * How a call ended without a response: the outcome it carries, and what the SDK stood in for Ostrel
 * with when no final frame decided it.
 */
final class Failure {
  private static final String INVALID_RESPONSE = "INVALID_RESPONSE";
  private static final String UNDECLARED_ERROR = "UNDECLARED_ERROR";

  /** The quota that throttled a call. */
  record Quota(String name, int limit, Duration window) {}

  private final OutcomeCode code;
  private final Executed executed;
  private final RejectReason rejectReason;
  private final String detail;
  private final String detailCode;
  private final int attempts;
  private final Optional<Duration> retryAfter;
  private final Optional<CallId> callId;
  private final Optional<Quota> quota;
  private final Optional<Interruption> interruption;

  private Failure(
      OutcomeCode code,
      Executed executed,
      RejectReason rejectReason,
      String detail,
      String detailCode,
      int attempts,
      Optional<Duration> retryAfter,
      Optional<CallId> callId,
      Optional<Quota> quota,
      Optional<Interruption> interruption) {
    this.code = code;
    this.executed = executed;
    this.rejectReason = rejectReason;
    this.detail = detail;
    this.detailCode = detailCode;
    this.attempts = attempts;
    this.retryAfter = retryAfter;
    this.callId = callId;
    this.quota = quota;
    this.interruption = interruption;
  }

  /** The failure a final frame's outcome says. */
  static Failure ofOutcome(OutcomeCode code, Outcome outcome) {
    return new Failure(
        code,
        Executed.fromWire(outcome.getExecutedValue()),
        RejectReason.fromWire(outcome.getRejectReasonValue()),
        outcome.getDetail(),
        outcome.getDetailCode(),
        outcome.getAttempts(),
        outcome.hasRetryAfter() ? duration(outcome.getRetryAfter()) : Optional.empty(),
        callIdOf(outcome.getCallId()),
        outcome.hasQuotaLimit()
            ? duration(outcome.getQuotaLimit().getWindow())
                .map(window ->
                    new Quota(
                        outcome.getQuotaLimit().getQuota(),
                        outcome.getQuotaLimit().getLimit(),
                        window))
            : Optional.empty(),
        Optional.empty());
  }

  /** The failure of a call whose op answered with an error it declares. */
  static Failure declared(DeclaredError error) {
    return new Failure(
        OutcomeCode.APP_ERROR,
        error.executed(),
        RejectReason.UNSPECIFIED,
        error.message(),
        "",
        0,
        Optional.empty(),
        Optional.empty(),
        Optional.empty(),
        Optional.empty());
  }

  /**
   * The failure the SDK reports when no final frame of the gateway reached the caller, or when it
   * stands in for a call it never sent or a result it cannot read. The one home of what a caller
   * may conclude from each interruption, the execution above all.
   */
  static Failure interrupted(Interruption interruption) {
    OutcomeCode code;
    Executed executed;
    RejectReason reason = RejectReason.UNSPECIFIED;
    String detailCode = "";
    switch (interruption) {
      case Interruption.BeforeAccepted before -> {
        code = OutcomeCode.UNAVAILABLE;
        executed =
            before.broken() instanceof StreamBroken.NeverWritten ? Executed.NO : Executed.UNKNOWN;
      }
      case Interruption.Reattach ignored -> {
        code = OutcomeCode.UNAVAILABLE;
        executed = Executed.UNKNOWN;
      }
      case Interruption.StreamLost ignored -> {
        code = OutcomeCode.STREAM_INTERRUPTED;
        executed = Executed.UNKNOWN;
      }
      case Interruption.AttachUnauthenticated ignored -> {
        code = OutcomeCode.UNAVAILABLE;
        executed = Executed.UNKNOWN;
      }
      case Interruption.DeadlinePassed ignored -> {
        code = OutcomeCode.DEADLINE_EXCEEDED;
        executed = Executed.UNKNOWN;
      }
      case Interruption.Protocol ignored -> {
        code = OutcomeCode.INTERNAL;
        executed = Executed.UNKNOWN;
      }
      case Interruption.Unauthenticated ignored -> {
        code = OutcomeCode.REJECTED;
        executed = Executed.NO;
        reason = RejectReason.UNAUTHENTICATED;
      }
      case Interruption.InvalidRequest ignored -> {
        code = OutcomeCode.REJECTED;
        executed = Executed.NO;
        reason = RejectReason.INVALID_ARGUMENT;
      }
      case Interruption.UnreadableResponse unreadable -> {
        code = OutcomeCode.INTERNAL;
        executed = unreadable.executed();
        detailCode = INVALID_RESPONSE;
      }
      case Interruption.UndeclaredError undeclared -> {
        code = OutcomeCode.RESPONDER_FAILED;
        executed = undeclared.executed();
        detailCode = UNDECLARED_ERROR;
      }
    }
    return new Failure(
        code,
        executed,
        reason,
        interruption.message(),
        detailCode,
        0,
        Optional.empty(),
        Optional.empty(),
        Optional.empty(),
        Optional.of(interruption));
  }

  OutcomeCode code() {
    return code;
  }

  Executed executed() {
    return executed;
  }

  RejectReason rejectReason() {
    return rejectReason;
  }

  String detail() {
    return detail;
  }

  String detailCode() {
    return detailCode;
  }

  int attempts() {
    return attempts;
  }

  Optional<Duration> retryAfter() {
    return retryAfter;
  }

  Optional<CallId> callId() {
    return callId;
  }

  Optional<Quota> quota() {
    return quota;
  }

  /** What the SDK stood in for; nothing when a final frame of the gateway decided the call. */
  Optional<Interruption> interruption() {
    return interruption;
  }

  /** The code and the execution, and the detail the gateway gave. */
  String message() {
    String head = "the call ended " + code + ", executed " + executed;
    return detail.isEmpty() || interruption.isPresent() ? head : head + ": " + detail;
  }

  private static Optional<Duration> duration(com.google.protobuf.Duration wire) {
    Duration duration = Duration.ofSeconds(wire.getSeconds(), wire.getNanos());
    return duration.isNegative() ? Optional.empty() : Optional.of(duration);
  }

  private static Optional<CallId> callIdOf(String text) {
    try {
      return Optional.of(CallId.parse(text));
    } catch (IllegalArgumentException notACallId) {
      return Optional.empty();
    }
  }
}
