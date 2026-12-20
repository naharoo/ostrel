package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.BranchResult;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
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
  private int streams = 1;
  private ProgressReport lastReported;
  private Optional<TraceContext> trace = Optional.empty();
  private Propagation.CallSpan span = Propagation.CallSpan.none();

  /** A call accepted on {@code stream}, which has carried its {@code Accepted} already. */
  RunningCall(Gateway gateway, AcceptedCall call, CallStream stream, Following following) {
    this.gateway = gateway;
    this.call = call;
    this.following = following;
    this.open = stream;
    this.accepted = true;
  }

  /**
   * Says the trace context every re-attach of this call carries, which is what the call or the
   * attach that began it sent and not the context the application is in by then, and the span that
   * ends when the call is over or left.
   */
  RunningCall traced(Optional<TraceContext> trace, Propagation.CallSpan span) {
    this.trace = trace;
    this.span = span;
    return this;
  }

  AcceptedCall call() {
    return call;
  }

  /** What following the call settled next. */
  sealed interface Step {
    /** One branch of a Broadcast ended. */
    record Branch(BranchResult frame) implements Step {}

    /** The call was decided, with the branches its final frame lists if it is a Broadcast. */
    record Decided(Completion outcome, List<BranchResult> listed) implements Step {}

    /** The call cannot be followed any further, and this is how it ended for the caller. */
    record Over(Completion completion) implements Step {}
  }

  /** How many streams of the call were opened, which tells a frame read already from a repeat. */
  int streams() {
    return streams;
  }

  /** Stops following: the stream is closed and the call is left as it is. */
  void close() {
    if (open != null) {
      open.conversation().close();
      open = null;
    }
    span.end();
  }

  /**
   * How the call ended. A stream that breaks is re-attached to by call id with what is left of the
   * original deadline, after a wait that widens with every failure, until the call answers or its
   * deadline passes. The reports of the call go to {@code observe} on the way, a repeat of the one
   * delivered last dropped.
   */
  Completion result(Consumer<ProgressReport> observe) {
    try {
      return switch (next(observe)) {
        case Step.Branch branch ->
            violated(ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.BRANCH));
        case Step.Decided decided -> decided.outcome();
        case Step.Over over -> over.completion();
      };
    } finally {
      close();
    }
  }

  /**
   * The next branch or the decision of the call, re-attaching through whatever breaks as {@link
   * #result} does. A call that cannot be followed any further ends as the completion that says why.
   */
  Step next(Consumer<ProgressReport> observe) {
    while (true) {
      if (open != null) {
        Optional<Step> step = follow(observe);
        if (step.isPresent()) {
          recorded(step.get());
          return step.get();
        }
        open.conversation().close();
        open = null;
      }
      failures = Math.min(failures + 1, Integer.MAX_VALUE - 1);
      switch (reAttach()) {
        case Next.Stream next -> {
          open = next.stream();
          accepted = false;
          streams++;
        }
        case Next.Again again -> {}
        case Next.Over over -> {
          Step ended = new Step.Over(over.completion());
          recorded(ended);
          return ended;
        }
      }
    }
  }

  /** Ends the span of the call with how the call was decided, when this step decides it. */
  private void recorded(Step step) {
    switch (step) {
      case Step.Branch branch -> {}
      case Step.Decided decided -> span.finish(decided.outcome());
      case Step.Over over -> span.finish(over.completion());
    }
  }

  /** Tells the gateway this caller stops waiting, which leaves the call running. */
  void detach() {
    if (open != null) {
      open.detach();
      open = null;
    }
    span.end();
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

  /** Reads one stream of the call up to the next branch or its end, or nothing when it broke. */
  private Optional<Step> follow(Consumer<ProgressReport> observe) {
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
            return over(violated(ProtocolViolation.acceptedTwice()));
          }
          if (!acceptedFrame.call().callId().equals(call.callId())) {
            return over(
                violated(
                    ProtocolViolation.attachedAnotherCall(acceptedFrame.call().callId().value())));
          }
          accepted = true;
        }
        case Read.Branch branch -> {
          return Optional.of(new Step.Branch(branch.frame()));
        }
        case Read.Completed completed -> {
          return Optional.of(new Step.Decided(completed.completion(), List.of()));
        }
        case Read.Decided decided -> {
          return Optional.of(new Step.Decided(decided.completion(), decided.listed()));
        }
        case Read.Broken broken -> {
          return Optional.empty();
        }
        case Read.Violated violated -> {
          return over(violated(violated.violation()));
        }
      }
    }
  }

  private static Optional<Step> over(Completion completion) {
    return Optional.of(new Step.Over(completion));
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
    AttachHeader.Builder reattach =
        AttachHeader.newBuilder()
            .setCallId(call.callId().value())
            .setTimeout(Durations.toProto(left.get()));
    trace.ifPresent(reattach::setTrace);
    AttachHeader header = reattach.build();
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
