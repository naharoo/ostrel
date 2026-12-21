package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.BranchResult;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.GetCallRequest;
import io.github.naharoo.ostrel.sdk.wire.KeySelector;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.OptionalLong;
import java.util.function.Consumer;

/**
 * The calls a client makes: a call is submitted, submitted again only when the node can tell the
 * second submission from a new call, and followed through whatever breaks once Ostrel accepted it.
 */
final class Calls {
  /** The deadline of a keyed call that is submitted again. */
  static final Wait CALL_DEADLINE = Wait.named("sdk-call-deadline");

  /** The window within which a keyed call is submitted again. */
  static final Wait RESUBMISSION_WINDOW = Wait.named("sdk-resubmission-window");

  /** The wait between two submissions of a keyed call. */
  static final Wait RESUBMISSION_BACKOFF = Wait.named("sdk-resubmission-backoff");

  /**
   * How many times a keyed call is submitted in all: the first time and each break before
   * acceptance.
   */
  private static final int SUBMISSIONS = 4;

  /** How long after its first submission a keyed call may still be submitted again. */
  static final Duration WINDOW = Duration.ofSeconds(60);

  /** A call that could not be sent or followed to its acceptance, and why. */
  private static final class StartFailed extends Exception {
    private static final long serialVersionUID = 1L;

    private final transient Failure failure;

    StartFailed(Failure failure) {
      super(null, null, false, false);
      this.failure = failure;
    }

    static StartFailed of(Interruption interruption) {
      return new StartFailed(Failure.interrupted(interruption));
    }
  }

  /** What one submission settled, and the connection it was sent on if that is known. */
  private record Submitted(Started started, Failure failure, Optional<Generation> connection) {}

  private final Gateway gateway;

  private final Propagation propagation;

  Calls(Gateway gateway) {
    this(gateway, Propagation.global());
  }

  Calls(Gateway gateway, Propagation propagation) {
    this.gateway = gateway;
    this.propagation = propagation;
  }

  Gateway gateway() {
    return gateway;
  }

  /**
   * Submits the call and answers once Ostrel accepted it, or with how it ended before that.
   *
   * <p>A call whose stream broke before Ostrel accepted it is submitted again with the same key if
   * the contract marks it as keyed (naming a key does not): at most four submissions in all, and
   * only while the caller's timeout leaves room. Any other call is never submitted again, because a
   * second submission could run the caller's op twice; a request proved never written is not a
   * submission and is sent once more whatever the call is.
   */
  Started start(CallRequest call, Following following) {
    Propagation.CallSpan span = propagation.begin(call.op());
    try {
      Started started = startUnder(call, following, span);
      span.started(started);
      return started;
    } finally {
      span.end();
    }
  }

  /**
   * Starts the call as {@code start} does and leaves its span open: the span of a call that is
   * waited on ends with its result.
   */
  private Started startUnder(CallRequest call, Following following, Propagation.CallSpan span) {
    if (call.namesAnEmptyKey()) {
      return finished(
          Failure.interrupted(
              new Interruption.InvalidRequest(
                  "the idempotency key of `" + call.op() + "` is empty")));
    }
    CallRequest sent = call.traced(span.trace());
    Started started;
    try {
      started = sent.isKeyed() ? startKeyed(sent, following) : submit(sent, following);
    } catch (StartFailed failed) {
      return finished(failed.failure);
    }
    if (started instanceof Started.Running running) {
      running.running().traced(sent.trace());
    }
    return started;
  }

  /**
   * Opens a streaming call and answers once Ostrel accepted it, or with how it ended before that. A
   * streaming call is sent once: it is never submitted again, whatever its contract says, and never
   * attached to, because a second stream would carry items the first one already delivered. A
   * stream that gave no accepted call is closed.
   */
  Either<StreamingCall.Opened, Failure> openStreaming(CallRequest call) {
    Propagation.CallSpan span = propagation.begin(call.op());
    CallHeader header = call.traced(span.trace()).header();
    OptionalLong firstItem =
        header.hasPayload() ? OptionalLong.of(header.getPayload().size()) : OptionalLong.empty();
    Conversation conversation;
    try {
      conversation = gateway.invokeStreaming(header);
    } catch (RpcFailed failed) {
      Failure failure = Failure.interrupted(failed.beforeAccepted());
      span.finish(new Completion.Failed(failure));
      return Either.right(failure);
    } catch (RuntimeException | Error unexpected) {
      span.end();
      throw unexpected;
    }
    CallStream stream = new CallStream(conversation, gateway.time());
    StreamRead first = stream.readStreaming();
    if (first instanceof StreamRead.Accepted accepted) {
      span.accepted(accepted.call().callId());
      return Either.left(new StreamingCall.Opened(this, stream, accepted.call(), firstItem, span));
    }
    conversation.close();
    Failure failure = failureBefore(first);
    span.finish(new Completion.Failed(failure));
    return Either.right(failure);
  }

  private static Failure failureBefore(StreamRead read) {
    return switch (read) {
      case StreamRead.Final ended ->
          ended.completion() instanceof Completion.Failed failed
              ? failed.failure()
              : Failure.interrupted(
                  new Interruption.Protocol(ProtocolViolation.completedBeforeAccepted()));
      case StreamRead.Item item -> beforeAccepted(ProtocolViolation.FrameKind.ITEM);
      case StreamRead.Credits credits -> beforeAccepted(ProtocolViolation.FrameKind.CREDITS);
      case StreamRead.Broken broken ->
          Failure.interrupted(new Interruption.BeforeAccepted(broken.broken()));
      case StreamRead.Violated violated ->
          Failure.interrupted(new Interruption.Protocol(violated.violation()));
      case StreamRead.Accepted accepted -> throw new AssertionError("an accepted call opens");
    };
  }

  private static Failure beforeAccepted(ProtocolViolation.FrameKind frame) {
    return Failure.interrupted(new Interruption.Protocol(ProtocolViolation.beforeAccepted(frame)));
  }

  /** Submits the call and waits for how it ends, which ends its span. */
  Completion call(CallRequest call, Consumer<ProgressReport> observe) {
    Propagation.CallSpan span = propagation.begin(call.op());
    try {
      Completion completion =
          switch (startUnder(call, Following.RESULT, span)) {
            case Started.Running running -> {
              span.accepted(running.running().call().callId());
              yield running.running().result(observe);
            }
            case Started.Finished finished -> finished.completion();
          };
      span.finish(completion);
      return completion;
    } finally {
      span.end();
    }
  }

  /** Attaches to a call another stream or another process started. */
  Started attach(
      CallId callId, Optional<String> expectedOp, Optional<Duration> timeout, Following following) {
    AttachHeader.Builder header = AttachHeader.newBuilder().setCallId(callId.value());
    expectedOp.ifPresent(header::setExpectedOp);
    timeout.ifPresent(limit ->
        header.setTimeout(
            com.google.protobuf.Duration.newBuilder()
                .setSeconds(limit.getSeconds())
                .setNanos(limit.getNano())));
    Optional<TraceContext> trace = propagation.current();
    trace.ifPresent(header::setTrace);
    try {
      Conversation stream;
      try {
        stream = gateway.attach(header.build(), following);
      } catch (RpcFailed failed) {
        throw StartFailed.of(failed.onAttach());
      }
      Started started =
          joined(new CallStream(stream, gateway.time()), Optional.of(callId), following);
      if (started instanceof Started.Running running) {
        running.running().traced(trace);
      }
      return started;
    } catch (StartFailed failed) {
      return finished(failed.failure);
    }
  }

  /** Asks Ostrel to stop the call, for every party waiting on it. */
  CallSnapshot cancel(CallId callId, String reason) throws RpcFailed {
    return gateway.cancel(
        CancelRequest.newBuilder()
            .setCallId(callId.value())
            .setReason(RunningCall.checkedReason(reason))
            .build());
  }

  /** Asks Ostrel to stop the call that {@code key} names for {@code op}. */
  CallSnapshot cancelByKey(String op, String key, String reason) throws RpcFailed {
    return gateway.cancel(
        CancelRequest.newBuilder()
            .setKey(KeySelector.newBuilder().setOp(op).setIdempotencyKey(key))
            .setReason(RunningCall.checkedReason(reason))
            .build());
  }

  /** Where the call stands, without waiting on it. */
  CallSnapshot status(CallId callId, boolean withResult) throws RpcFailed {
    return gateway.callStatus(
        GetCallRequest.newBuilder().setCallId(callId.value()).setIncludeResult(withResult).build());
  }

  private static Started finished(Failure failure) {
    return new Started.Finished(new Completion.Failed(failure));
  }

  private Started submit(CallRequest call, Following following) throws StartFailed {
    Conversation stream = open(call, following);
    return joined(new CallStream(stream, gateway.time()), Optional.empty(), following);
  }

  private Conversation open(CallRequest call, Following following) throws StartFailed {
    try {
      return gateway.invoke(call.header(), following);
    } catch (RpcFailed failed) {
      throw StartFailed.of(failed.beforeAccepted());
    }
  }

  /**
   * Submits a call the node can recognise, again while it broke before acceptance and the window of
   * resubmission is open. Every bound is measured on the monotonic clock from the first submission.
   */
  private Started startKeyed(CallRequest call, Following following) throws StartFailed {
    Time time = gateway.time();
    Moment started = time.now();
    Optional<Moment> deadline = call.timeoutLimit().flatMap(started::checkedPlus);
    Optional<Moment> windowCloses = started.checkedPlus(WINDOW);
    int failures = 0;
    Failure lastBreak = null;
    while (true) {
      Optional<Duration> left = deadline.map(moment -> moment.since(time.now()));
      CallRequest next = call;
      if (left.isPresent()) {
        Optional<Duration> whole = Durations.wholeMicroseconds(left.get());
        if (whole.isEmpty()) {
          throw StartFailed.of(new Interruption.DeadlinePassed());
        }
        left = whole;
        if (failures > 0) {
          next = call.withTimeout(whole.get());
        }
      }
      Optional<Duration> window =
          failures > 0 ? windowCloses.map(closes -> closes.since(time.now())) : Optional.empty();
      Optional<Submitted> submitted;
      CallRequest sending = next;
      try {
        submitted =
            left.isEmpty()
                ? submitWithin(sending, following, window)
                : Bounded.run(
                    time,
                    CALL_DEADLINE,
                    left.get(),
                    () -> submitWithin(sending, following, window));
      } catch (Time.Elapsed elapsed) {
        throw StartFailed.of(new Interruption.DeadlinePassed());
      }
      if (submitted.isEmpty()) {
        throw lastBreak != null
            ? new StartFailed(lastBreak)
            : StartFailed.of(new Interruption.DeadlinePassed());
      }
      failures++;
      Submitted settled = submitted.get();
      if (settled.started != null) {
        return settled.started;
      }
      Failure failure = settled.failure;
      if (failures < SUBMISSIONS && brokeBeforeAcceptance(failure)) {
        if (!isNoAnswer(failure)) {
          gateway.abandonConnection(settled.connection);
        }
        Duration wait = gateway.backoff().after(failures);
        Optional<Moment> resume = time.now().checkedPlus(wait);
        Optional<Moment> ends = earliest(deadline, windowCloses);
        if (resume.isPresent() && ends.isPresent() && resume.get().compareTo(ends.get()) >= 0) {
          time.sleepUntil(RESUBMISSION_BACKOFF, ends.get());
        } else {
          time.sleep(RESUBMISSION_BACKOFF, wait);
        }
        Moment now = time.now();
        if (deadline.isPresent() && now.compareTo(deadline.get()) >= 0) {
          throw StartFailed.of(new Interruption.DeadlinePassed());
        }
        if (windowCloses.isPresent() && now.compareTo(windowCloses.get()) >= 0) {
          throw new StartFailed(failure);
        }
        lastBreak = failure;
      } else if (neverWritten(failure)) {
        throw new StartFailed(lastBreak != null ? lastBreak : failure);
      } else {
        throw new StartFailed(failure);
      }
    }
  }

  /**
   * One submission, given up when {@code window} is over, which is before the call's header is
   * written when the token or the connection is what is slow. After the stream is open it is
   * followed as any other.
   */
  private Optional<Submitted> submitWithin(
      CallRequest call, Following following, Optional<Duration> window) {
    Either<Conversation, Failure> opened;
    if (window.isEmpty()) {
      opened = tryOpen(call, following);
    } else {
      try {
        opened =
            Bounded.run(
                gateway.time(), RESUBMISSION_WINDOW, window.get(), () -> tryOpen(call, following));
      } catch (Time.Elapsed elapsed) {
        return Optional.empty();
      }
    }
    if (opened instanceof Either.Right<Conversation, Failure> refused) {
      return Optional.of(new Submitted(null, refused.value(), Optional.empty()));
    }
    Conversation stream = ((Either.Left<Conversation, Failure>) opened).value();
    Optional<Generation> connection = Optional.of(stream.generation());
    try {
      return Optional.of(
          new Submitted(
              joined(new CallStream(stream, gateway.time()), Optional.empty(), following),
              null,
              connection));
    } catch (StartFailed failed) {
      return Optional.of(new Submitted(null, failed.failure, connection));
    }
  }

  private Either<Conversation, Failure> tryOpen(CallRequest call, Following following) {
    try {
      return Either.left(open(call, following));
    } catch (StartFailed failed) {
      return Either.right(failed.failure);
    }
  }

  /**
   * Reads the first frame of a stream that was to join a call: the accepted call, or how the call
   * had already ended. {@code joining} is the call an attachment named, which the gateway must
   * answer about.
   */
  private Started joined(CallStream stream, Optional<CallId> joining, Following following)
      throws StartFailed {
    try {
      return switch (stream.read()) {
        case Read.Accepted accepted -> {
          if (joining.isPresent() && !joining.get().equals(accepted.call().callId())) {
            throw protocol(ProtocolViolation.attachedAnotherCall(accepted.call().callId().value()));
          }
          yield new Started.Running(new RunningCall(gateway, accepted.call(), stream, following));
        }
        case Read.Completed completed -> {
          if (completed.completion() instanceof Completion.Failed || joining.isPresent()) {
            yield new Started.Finished(completed.completion());
          }
          throw protocol(ProtocolViolation.completedBeforeAccepted());
        }
        case Read.Decided decided -> {
          if (joining.isPresent()) {
            yield new Started.Finished(decided.completion(), List.of(), decided.listed());
          }
          throw protocol(ProtocolViolation.completedBeforeAccepted());
        }
        case Read.Branch branch -> {
          if (joining.isPresent() && following == Following.BRANCHES) {
            yield finishedAfter(stream, branch.frame());
          }
          throw protocol(ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.BRANCH));
        }
        case Read.Progress progress ->
            throw protocol(ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.PROGRESS));
        case Read.Broken broken ->
            throw StartFailed.of(new Interruption.BeforeAccepted(broken.broken()));
        case Read.Violated violated -> throw protocol(violated.violation());
      };
    } catch (StartFailed | RuntimeException | Error failed) {
      stream.conversation().close();
      throw failed;
    }
  }

  /**
   * Reads the rest of the stream of a Broadcast that had ended when it was attached to, which began
   * with a branch: the other branches it owes, then the final frame.
   */
  private static Started finishedAfter(CallStream stream, BranchResult first) throws StartFailed {
    List<BranchResult> received = new ArrayList<>(List.of(first));
    while (true) {
      switch (stream.read()) {
        case Read.Branch branch -> {
          if (received.stream()
              .anyMatch(seen -> seen.getGroup().equals(branch.frame().getGroup()))) {
            throw protocol(ProtocolViolation.branchRepeated(branch.frame().getGroup()));
          }
          received.add(branch.frame());
        }
        case Read.Completed completed -> {
          return new Started.Finished(completed.completion(), received, List.of());
        }
        case Read.Decided decided -> {
          return new Started.Finished(decided.completion(), received, decided.listed());
        }
        case Read.Accepted accepted -> throw protocol(ProtocolViolation.acceptedAfterBranch());
        case Read.Progress progress ->
            throw protocol(ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.PROGRESS));
        case Read.Broken broken ->
            throw StartFailed.of(new Interruption.BeforeAccepted(broken.broken()));
        case Read.Violated violated -> throw protocol(violated.violation());
      }
    }
  }

  private static StartFailed protocol(ProtocolViolation violation) {
    return StartFailed.of(new Interruption.Protocol(violation));
  }

  private static Optional<Moment> earliest(Optional<Moment> first, Optional<Moment> second) {
    if (first.isEmpty()) {
      return second;
    }
    if (second.isEmpty()) {
      return first;
    }
    return first.get().compareTo(second.get()) <= 0 ? first : second;
  }

  /**
   * Whether a failure says the submission never reached a node, because the SDK had no token to
   * write it with. For a resubmission that says nothing of the call: an earlier submission may have
   * been admitted, and its break is what the caller is told.
   */
  private static boolean neverWritten(Failure failure) {
    return switch (failure.interruption().orElse(null)) {
      case Interruption.Unauthenticated unauthenticated -> true;
      case Interruption.BeforeAccepted before ->
          before.broken() instanceof StreamBroken.NeverWritten;
      case null, default -> false;
    };
  }

  /**
   * Whether a failure says the node may have admitted the call without telling the caller, in a way
   * another submission may not meet again: a stream that closed or moved, or an rpc a later try may
   * pass.
   */
  private static boolean brokeBeforeAcceptance(Failure failure) {
    if (!(failure.interruption().orElse(null) instanceof Interruption.BeforeAccepted before)) {
      return false;
    }
    return switch (before.broken()) {
      case StreamBroken.Closed closed -> true;
      case StreamBroken.Moved moved -> true;
      case StreamBroken.NoNodeAnswered none -> true;
      // The silence that ends a stream outlasts the window of resubmission, so a resubmission
      // would always be written past it.
      case StreamBroken.Silent silent -> false;
      case StreamBroken.Rpc rpc -> rpc.code() == RpcCode.UNAVAILABLE;
      case StreamBroken.NeverWritten unwritten -> false;
    };
  }

  private static boolean isNoAnswer(Failure failure) {
    return failure.interruption().orElse(null) instanceof Interruption.BeforeAccepted before
        && before.broken() instanceof StreamBroken.NoNodeAnswered;
  }
}
