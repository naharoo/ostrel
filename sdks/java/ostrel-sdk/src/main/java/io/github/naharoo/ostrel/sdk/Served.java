package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.AttemptRef;
import io.github.naharoo.ostrel.sdk.wire.AttemptState;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;

/** The frames a responder reads from the node, and what each says. */
sealed interface Served {
  /** The node welcomed the Session. */
  record Welcome(Welcomed welcomed) implements Served {}

  /** The node holds the registration it knows as {@code regRef} under {@code regId}. */
  record Registered(String regRef, RegId regId) implements Served {}

  /** The node refused a registration. */
  record RegisterFailed(String regRef, RejectReason reason, List<String> violations)
      implements Served {}

  /** Whether the node still holds a registration. */
  record RegLive(RegId regId, boolean live) {}

  /** What the node made of an attempt. */
  enum AttemptStatus {
    RUNNING,
    CANCEL_REQUESTED,
    GONE
  }

  /** What the node says of one attempt. */
  record AttemptReport(AttemptKey attempt, AttemptStatus status, String cancelReason) {}

  /** The node's answer to a heartbeat. */
  record HeartbeatAck(List<RegLive> registrations, List<AttemptReport> attempts)
      implements Served {}

  /** The node renewed the authentication of the Session. */
  record ReAuthed() implements Served {}

  /** The node asks the responder to continue elsewhere. */
  record GoAway(Optional<Duration> reconnectAfter) implements Served {}

  /** The node claims nothing more for the Session and has sent what it had claimed. */
  record Drained() implements Served {}

  record Invocation(Invoked invoked) implements Served {}

  record Unreadable(UnreadableInvocation invocation) implements Served {}

  record ResultAck(AttemptKey attempt, boolean accepted, boolean retry) implements Served {}

  record Cancel(AttemptKey attempt, String reason) implements Served {}

  record StreamItem(AttemptKey attempt, long seq, ByteString payload) implements Served {}

  record StreamCredits(AttemptKey attempt, int items, long bytes) implements Served {}

  record StreamHalfClose(AttemptKey attempt, long seq) implements Served {}

  record StreamEnd(AttemptKey attempt, OutcomeCode code, String detailCode) implements Served {}

  /**
   * Reads a frame of the node.
   *
   * @throws SessionViolation if the frame breaks the protocol
   */
  static Served of(SessionServerFrame frame) throws SessionViolation {
    return switch (frame.getFrameCase()) {
      case FRAME_NOT_SET ->
          throw new SessionViolation(
              SessionViolation.Kind.EMPTY_FRAME, "a server frame of the Session carries no frame");
      case WELCOME -> new Welcome(Welcomed.of(frame));
      case REGISTERED ->
          new Registered(
              frame.getRegistered().getRegRef(), regId(frame.getRegistered().getRegId()));
      case REGISTER_FAILED ->
          new RegisterFailed(
              frame.getRegisterFailed().getRegRef(),
              RejectReason.fromWire(frame.getRegisterFailed().getReasonValue()),
              List.copyOf(frame.getRegisterFailed().getViolationsList()));
      case HEARTBEAT_ACK -> heartbeatAck(frame);
      case REAUTH_OK -> new ReAuthed();
      case GO_AWAY ->
          new GoAway(
              frame.getGoAway().hasReconnectAfter()
                  ? Optional.of(Durations.ofProto(frame.getGoAway().getReconnectAfter()))
                  : Optional.empty());
      case DRAINED -> new Drained();
      case INVOCATION -> Invocations.read(frame.getInvocation());
      case RESULT_ACK ->
          new ResultAck(
              named(frame.getResultAck().hasRef(), frame.getResultAck().getRef()),
              frame.getResultAck().getAccepted(),
              frame.getResultAck().getRetry());
      case CANCEL ->
          new Cancel(
              named(frame.getCancel().hasRef(), frame.getCancel().getRef()),
              frame.getCancel().getReason());
      case ITEM ->
          new StreamItem(
              named(frame.getItem().hasRef(), frame.getItem().getRef()),
              frame.getItem().getSeq(),
              frame.getItem().getPayload());
      case STREAM_CREDITS ->
          new StreamCredits(
              named(frame.getStreamCredits().hasRef(), frame.getStreamCredits().getRef()),
              frame.getStreamCredits().getItems(),
              frame.getStreamCredits().getBytes());
      case HALF_CLOSE ->
          new StreamHalfClose(
              named(frame.getHalfClose().hasRef(), frame.getHalfClose().getRef()),
              frame.getHalfClose().getSeq());
      case STREAM_END -> streamEnd(frame);
    };
  }

  private static Served streamEnd(SessionServerFrame frame) throws SessionViolation {
    AttemptKey attempt = named(frame.getStreamEnd().hasRef(), frame.getStreamEnd().getRef());
    if (!frame.getStreamEnd().hasOutcome()) {
      return new StreamEnd(attempt, OutcomeCode.STREAM_INTERRUPTED, "");
    }
    var outcome = frame.getStreamEnd().getOutcome();
    return new StreamEnd(
        attempt,
        OutcomeCode.fromWire(outcome.getCodeValue()).orElse(OutcomeCode.STREAM_INTERRUPTED),
        outcome.getDetailCode());
  }

  static AttemptKey named(boolean present, AttemptRef ref) throws SessionViolation {
    if (!present) {
      throw new SessionViolation(
          SessionViolation.Kind.NO_ATTEMPT, "a frame of the session names no attempt");
    }
    try {
      return AttemptKey.parse(ref);
    } catch (IllegalArgumentException unreadable) {
      throw new SessionViolation(
          SessionViolation.Kind.ATTEMPT_UNREADABLE,
          "the session names `" + unreadable.getMessage() + "`, which is no attempt");
    }
  }

  private static Served heartbeatAck(SessionServerFrame frame) throws SessionViolation {
    List<RegLive> registrations = new ArrayList<>();
    for (var state : frame.getHeartbeatAck().getRegistrationsList()) {
      registrations.add(new RegLive(regId(state.getRegId()), state.getLive()));
    }
    List<AttemptReport> attempts = new ArrayList<>();
    for (AttemptState state : frame.getHeartbeatAck().getAttemptsList()) {
      attempts.add(
          new AttemptReport(attempt(state), status(state.getState()), state.getCancelReason()));
    }
    return new HeartbeatAck(List.copyOf(registrations), List.copyOf(attempts));
  }

  private static AttemptStatus status(AttemptState.State state) throws SessionViolation {
    return switch (state) {
      case RUNNING -> AttemptStatus.RUNNING;
      case CANCEL_REQUESTED -> AttemptStatus.CANCEL_REQUESTED;
      case GONE -> AttemptStatus.GONE;
      case STATE_UNSPECIFIED, UNRECOGNIZED ->
          throw new SessionViolation(
              SessionViolation.Kind.ATTEMPT_STATE_UNREADABLE,
              "a HeartbeatAck reports an attempt in a state this sdk cannot read");
    };
  }

  private static AttemptKey attempt(AttemptState state) throws SessionViolation {
    if (!state.hasRef()) {
      throw new SessionViolation(
          SessionViolation.Kind.NO_ATTEMPT, "a frame of the session names no attempt");
    }
    AttemptRef ref = state.getRef();
    try {
      return AttemptKey.parse(ref);
    } catch (IllegalArgumentException unreadable) {
      throw new SessionViolation(
          SessionViolation.Kind.ATTEMPT_UNREADABLE,
          "the session names `" + unreadable.getMessage() + "`, which is no attempt");
    }
  }

  private static RegId regId(String text) throws SessionViolation {
    try {
      return RegId.parse(text);
    } catch (IllegalArgumentException unreadable) {
      throw new SessionViolation(
          SessionViolation.Kind.REG_ID_UNREADABLE,
          "the session names `" + text + "`, which is no registration");
    }
  }
}
