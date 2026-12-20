package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttemptRef;
import io.github.naharoo.ostrel.sdk.wire.SdkStatus;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import io.github.naharoo.ostrel.sdk.wire.Welcome;
import java.time.Duration;
import java.util.List;
import java.util.Set;

/**
 * What a node's {@code Welcome} says of the Session: the features it also lists, which are the only
 * ones the responder uses, and the cadence it keeps.
 *
 * @param sessionId the Session the node opened
 * @param leaseTtl how long the node waits for a heartbeat before it gives the Session up
 * @param heartbeatInterval how often the responder heartbeats
 * @param nodeCapabilities the features the node lists
 * @param deprecated whether the node says this SDK version is deprecated
 * @param gone the attempts a resumed Session no longer owns
 */
record Welcomed(
    String sessionId,
    Duration leaseTtl,
    Duration heartbeatInterval,
    Set<String> nodeCapabilities,
    boolean deprecated,
    List<Attempt> gone) {
  private static final String DRAIN_ACK = "drain_ack";
  private static final String PROGRESS = "progress";
  private static final String RESUME = "resume";

  /** One attempt of a call, as a Session names it. */
  record Attempt(String callId, String branch, int attempt) {}

  /** The Session the first frame a node sent opens. */
  static Welcomed of(SessionServerFrame first) throws SessionViolation {
    if (first.getFrameCase() == SessionServerFrame.FrameCase.FRAME_NOT_SET) {
      throw new SessionViolation(
          SessionViolation.Kind.EMPTY_FRAME, "a server frame of the Session carries no frame");
    }
    if (first.getFrameCase() != SessionServerFrame.FrameCase.WELCOME) {
      throw new SessionViolation(
          SessionViolation.Kind.FIRST_FRAME_NOT_WELCOME,
          "the first frame of a Session is " + first.getFrameCase() + ", not a welcome");
    }
    Welcome welcome = first.getWelcome();
    if (welcome.getSessionId().isEmpty()) {
      throw new SessionViolation(
          SessionViolation.Kind.WELCOME_WITHOUT_SESSION_ID, "the welcome names no session");
    }
    Duration heartbeat =
        positive(welcome.hasHeartbeatInterval(), welcome.getHeartbeatInterval())
            .orElseThrow(() ->
                new SessionViolation(
                    SessionViolation.Kind.WELCOME_HEARTBEAT_INTERVAL,
                    "the welcome names no heartbeat interval above nothing"));
    Duration lease =
        positive(welcome.hasLeaseTtl(), welcome.getLeaseTtl())
            .orElseThrow(() ->
                new SessionViolation(
                    SessionViolation.Kind.WELCOME_LEASE_TTL,
                    "the welcome names no lease ttl above nothing"));
    return new Welcomed(
        welcome.getSessionId(),
        lease,
        heartbeat,
        Set.copyOf(welcome.getCapabilitiesList()),
        welcome.getSdkStatus() == SdkStatus.DEPRECATED,
        welcome.getGoneList().stream().map(Welcomed::attemptOf).toList());
  }

  /** Whether the node answers a {@code Drain} with {@code Drained}, which it must list to do. */
  boolean acknowledgesDrain() {
    return nodeCapabilities.contains(DRAIN_ACK);
  }

  /** Whether the node re-binds the registrations of a reconnecting responder. */
  boolean resumes() {
    return nodeCapabilities.contains(RESUME);
  }

  /** Whether the node takes the progress a handler reports. */
  boolean takesProgress() {
    return nodeCapabilities.contains(PROGRESS);
  }

  private static Attempt attemptOf(AttemptRef ref) {
    return new Attempt(ref.getCallId(), ref.getBranch(), ref.getAttempt());
  }

  private static java.util.Optional<Duration> positive(
      boolean present, com.google.protobuf.Duration wire) {
    if (!present) {
      return java.util.Optional.empty();
    }
    Duration duration = Duration.ofSeconds(wire.getSeconds(), wire.getNanos());
    return duration.isZero() || duration.isNegative()
        ? java.util.Optional.empty()
        : java.util.Optional.of(duration);
  }
}
