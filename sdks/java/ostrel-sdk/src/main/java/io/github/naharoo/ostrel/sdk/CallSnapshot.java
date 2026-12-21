package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.Final;
import java.time.Instant;
import java.util.Optional;
import java.util.regex.Pattern;

/** Where one call stands, as a status read and a cancel report it. */
public final class CallSnapshot {
  private static final Pattern OP_ID =
      Pattern.compile("[A-Za-z_][A-Za-z0-9_.]*/[A-Za-z_][A-Za-z0-9_]*");
  private static final long EARLIEST_SECOND = -62_135_596_800L;
  private static final long LATEST_SECOND = 253_402_300_799L;

  private final CallId callId;
  private final String op;
  private final CallState state;
  private final boolean cancelRequested;
  private final Optional<Instant> deadline;
  private final Optional<Completion> completion;

  private CallSnapshot(
      CallId callId,
      String op,
      CallState state,
      boolean cancelRequested,
      Optional<Instant> deadline,
      Optional<Completion> completion) {
    this.callId = callId;
    this.op = op;
    this.state = state;
    this.cancelRequested = cancelRequested;
    this.deadline = deadline;
    this.completion = completion;
  }

  /** What the {@code CallStatus} of a status read or a cancel says, or what is wrong with it. */
  static Either<CallSnapshot, ProtocolViolation> of(CallStatus status) {
    Optional<CallState> state = CallState.fromWire(status.getStateValue());
    if (state.isEmpty()) {
      return Either.right(ProtocolViolation.statusStateUnreadable());
    }
    CallId id;
    try {
      id = CallId.parse(status.getCallId());
    } catch (IllegalArgumentException notACallId) {
      return Either.right(ProtocolViolation.statusCallNotACallId(status.getCallId()));
    }
    if (!OP_ID.matcher(status.getOp()).matches()) {
      return Either.right(ProtocolViolation.statusOpNotAnOpId(status.getOp()));
    }
    Optional<Instant> deadline = Optional.empty();
    if (status.hasDeadline()) {
      com.google.protobuf.Timestamp at = status.getDeadline();
      if (at.getSeconds() < EARLIEST_SECOND
          || at.getSeconds() > LATEST_SECOND
          || at.getNanos() < 0
          || at.getNanos() > 999_999_999) {
        return Either.right(ProtocolViolation.statusDeadlineNotATime());
      }
      deadline = Optional.of(Instant.ofEpochSecond(at.getSeconds(), at.getNanos()));
    }
    Optional<Completion> completion =
        status.hasOutcome()
            ? Optional.of(
                Completion.ofFinal(
                    Final.newBuilder()
                        .setOutcome(status.getOutcome())
                        .setPayload(status.getPayload())
                        .addAllBranches(status.getBranchesList())
                        .build()))
            : Optional.empty();
    return Either.left(
        new CallSnapshot(
            id, status.getOp(), state.get(), status.getCancelRequested(), deadline, completion));
  }

  /**
   * The call the status is about, which a cancel by key tells the caller it found.
   *
   * @return the call id
   */
  public CallId callId() {
    return callId;
  }

  /**
   * The op the call is of.
   *
   * @return the op id
   */
  public String op() {
    return op;
  }

  /**
   * Where the call stands.
   *
   * @return the state
   */
  public CallState state() {
    return state;
  }

  /**
   * Whether a cancel of the call was asked for, which a running call may still be finishing.
   *
   * @return whether a cancel was asked for
   */
  public boolean cancelRequested() {
    return cancelRequested;
  }

  /**
   * When the call ends whatever happens, if the gateway said.
   *
   * @return the deadline
   */
  public Optional<Instant> deadline() {
    return deadline;
  }

  Optional<Completion> completion() {
    return completion;
  }
}
