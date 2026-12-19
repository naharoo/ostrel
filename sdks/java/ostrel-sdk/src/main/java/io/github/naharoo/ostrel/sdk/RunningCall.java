package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import java.time.Duration;
import java.time.Instant;
import java.util.Optional;
import java.util.function.Consumer;

/**
 * A call Ostrel accepted. Waiting on it re-attaches through whatever breaks, for as long as the
 * call's own deadline leaves room: nothing is ever submitted again, a re-attach names the call.
 */
final class RunningCall {
  /** The wait before a re-attach. */
  static final Wait REATTACH_BACKOFF = Wait.named("sdk-reattach-backoff");

  /** The bound of a re-attach by what is left of the call's deadline. */
  static final Wait REATTACH_DEADLINE = Wait.named("sdk-reattach-deadline");

  /** The bound of one attempt to open a stream on a call that Ostrel accepted. */
  static final Wait REATTACH_ATTEMPT = Wait.named("sdk-reattach-attempt");

  private static final int MAX_REASON_CHARACTERS = 256;

  /** What a re-attach settled. */
  private sealed interface Next {
    /** A new stream on the call. */
    record Stream(CallStream stream) implements Next {}

    /** No stream, and another try is worth it. */
    record Again() implements Next {}

    /** No stream will come, and this is how the call ended for the caller. */
    record Over(Completion completion) implements Next {}
  }

  private final Gateway gateway;
  private final AcceptedCall call;
  private final Following following;
  private CallStream open;
  private boolean accepted;
  private int failures;
  private ProgressReport lastReported;

  /** A call accepted on {@code stream}, which has carried its {@code Accepted} already. */
  RunningCall(Gateway gateway, AcceptedCall call, CallStream stream, Following following) {
    this.gateway = gateway;
    this.call = call;
    this.following = following;
    this.open = stream;
    this.accepted = true;
  }

  AcceptedCall call() {
    return call;
  }

  /**
   * How the call ended. A stream that breaks is re-attached to by call id with what is left of the
   * original deadline, after a wait that widens with every failure, until the call answers or its
   * deadline passes. The reports of the call go to {@code observe} on the way, a repeat of the one
   * delivered last dropped.
   */
  Completion result(Consumer<ProgressReport> observe) {
    try {
      while (true) {
        if (open != null) {
          Optional<Completion> ended = follow(observe);
          if (ended.isPresent()) {
            return ended.get();
          }
          open.conversation().close();
          open = null;
        }
        failures = Math.min(failures + 1, Integer.MAX_VALUE - 1);
        switch (reAttach()) {
          case Next.Stream next -> {
            open = next.stream();
            accepted = false;
          }
          case Next.Again again -> {}
          case Next.Over over -> {
            return over.completion();
          }
        }
      }
    } finally {
      if (open != null) {
        open.conversation().close();
      }
    }
  }

  /** Tells the gateway this caller stops waiting, which leaves the call running. */
  void detach() {
    if (open != null) {
      open.detach();
      open = null;
    }
  }

  /**
   * Asks Ostrel to stop the call, for every party waiting on it. The request is its own rpc, so a
   * cancel reaches the gateway even while the call's stream is broken.
   *
   * @throws IllegalArgumentException if the reason is longer than the gateway keeps, before
   *     anything is sent
   */
  CallSnapshot cancel(String reason) throws RpcFailed {
    return gateway.cancel(
        CancelRequest.newBuilder()
            .setCallId(call.callId().value())
            .setReason(checkedReason(reason))
            .build());
  }

  /** A cancel reason of at most 256 characters, or an {@link IllegalArgumentException}. */
  static String checkedReason(String reason) {
    int characters = reason.codePointCount(0, reason.length());
    if (characters > MAX_REASON_CHARACTERS) {
      throw new IllegalArgumentException(
          "a cancel reason has " + characters + " characters, more than " + MAX_REASON_CHARACTERS);
    }
    return reason;
  }

  /** Reads one stream of the call to its end, or nothing when the stream broke. */
  private Optional<Completion> follow(Consumer<ProgressReport> observe) {
    while (true) {
      switch (open.read()) {
        case Read.Progress progress -> {
          if (!progress.report().equals(lastReported)) {
            lastReported = progress.report();
            observe.accept(progress.report());
          }
        }
        case Read.Accepted acceptedFrame -> {
          if (accepted) {
            return Optional.of(violated(ProtocolViolation.acceptedTwice()));
          }
          if (!acceptedFrame.call().callId().equals(call.callId())) {
            return Optional.of(
                violated(
                    ProtocolViolation.attachedAnotherCall(acceptedFrame.call().callId().value())));
          }
          accepted = true;
        }
        case Read.Completed completed -> {
          return Optional.of(completed.completion());
        }
        case Read.Broken broken -> {
          return Optional.empty();
        }
        case Read.Violated violated -> {
          return Optional.of(violated(violated.violation()));
        }
      }
    }
  }

  /**
   * Opens a new stream on the call after {@code failures} of them have broken, having waited the
   * window the backoff drew. A stream, or how the call ended when no stream can be had.
   */
  private Next reAttach() {
    Time time = gateway.time();
    Optional<Duration> left = left();
    if (left.isEmpty()) {
      return deadlinePassed();
    }
    Duration drawn = gateway.backoff().after(failures);
    time.sleep(REATTACH_BACKOFF, drawn.compareTo(left.get()) < 0 ? drawn : left.get());
    left = left();
    if (left.isEmpty()) {
      return deadlinePassed();
    }
    AttachHeader header =
        AttachHeader.newBuilder()
            .setCallId(call.callId().value())
            .setTimeout(Durations.toProto(left.get()))
            .build();
    Either<Conversation, RpcFailed> attempt;
    try {
      attempt =
          Bounded.run(
              time,
              REATTACH_DEADLINE,
              left.get(),
              () -> {
                try {
                  gateway.holdToken();
                  return Either.<Conversation, RpcFailed>left(
                      gateway.attach(header, following, REATTACH_ATTEMPT));
                } catch (RpcFailed failed) {
                  return Either.<Conversation, RpcFailed>right(failed);
                }
              });
    } catch (Time.Elapsed elapsed) {
      return deadlinePassed();
    }
    if (attempt instanceof Either.Left<Conversation, RpcFailed> opened) {
      return new Next.Stream(new CallStream(opened.value(), time));
    }
    RpcFailed failed = ((Either.Right<Conversation, RpcFailed>) attempt).value();
    return retryOf(failed);
  }

  /**
   * Whether a re-attach that did not open a stream is worth another one: only a status a later
   * attempt may pass is, and every other refusal reaches the caller as the interruption it is.
   */
  private static Next retryOf(RpcFailed failed) {
    return switch (failed.kind()) {
      case NO_NODE_ANSWERED, UNWRITTEN -> new Next.Again();
      case REFUSED ->
          failed.code().isTransient()
              ? new Next.Again()
              : never(
                  new Interruption.Reattach(
                      new StreamBroken.Rpc(failed.code(), failed.getMessage())));
      case NO_TOKEN -> never(failed.onAttach());
      case VIOLATED -> never(failed.beforeAccepted());
    };
  }

  private static Next never(Interruption interruption) {
    return new Next.Over(Completion.failed(interruption));
  }

  private static Next deadlinePassed() {
    return never(new Interruption.DeadlinePassed());
  }

  /** What is left of the call's deadline in whole microseconds, or nothing once it has passed. */
  private Optional<Duration> left() {
    Duration left = Duration.between(gateway.time().wall(), call.deadline());
    if (left.isNegative() || left.isZero()) {
      return Optional.empty();
    }
    return Durations.wholeMicroseconds(left);
  }

  private static Completion violated(ProtocolViolation violation) {
    return Completion.failed(new Interruption.Protocol(violation));
  }

  /** The instant the call ends whatever happens. */
  Instant deadline() {
    return call.deadline();
  }
}
