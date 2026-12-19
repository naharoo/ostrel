package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import java.time.Duration;
import java.time.Instant;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.function.Function;

/**
 * One {@code Invoke} or {@code Attach} stream as a request-response caller reads it: the frames it
 * acts on, the keepalives that only prove the gateway is alive, and the reasons it carries nothing
 * more.
 */
final class CallStream {
  /** A call stream that carried no frame for three keepalive intervals. */
  static final Wait KEEPALIVE_SILENCE = Wait.named("sdk-keepalive-silence");

  /** A detaching caller waiting for the node to close the stream. */
  static final Wait DETACH_GRACE = Wait.named("sdk-detach-grace");

  private static final int MISSED_KEEPALIVES = 3;
  private static final Duration GRACE = Duration.ofSeconds(5);

  private final Conversation conversation;
  private final Time time;
  private Duration keepaliveInterval = AcceptedCall.DEFAULT_KEEPALIVE_INTERVAL;

  CallStream(Conversation conversation, Time time) {
    this.conversation = conversation;
    this.time = time;
  }

  Conversation conversation() {
    return conversation;
  }

  /** The next frame a caller acts on. A stream silent for three intervals is broken. */
  Read read() {
    return pull(this::act, Read.Broken::new);
  }

  /**
   * The next frame the caller of a streaming call acts on, with the keepalives dropped as {@link
   * #read} drops them.
   */
  StreamRead readStreaming() {
    return pull(this::actStreaming, StreamRead.Broken::new);
  }

  private <T> T pull(
      Function<InvokeServerFrame, Optional<T>> act, Function<StreamBroken, T> broken) {
    while (true) {
      Duration silence = keepaliveInterval.multipliedBy(MISSED_KEEPALIVES);
      StreamEvent<InvokeServerFrame> event;
      try {
        event = time.within(KEEPALIVE_SILENCE, silence, conversation.next());
      } catch (Time.Elapsed elapsed) {
        conversation.close();
        return broken.apply(new StreamBroken.Silent(silence));
      } catch (java.util.concurrent.ExecutionException neverFails) {
        throw new IllegalStateException(neverFails.getCause());
      }
      switch (event) {
        case StreamEvent.End<InvokeServerFrame> end -> {
          return broken.apply(brokenBy(end.status()));
        }
        case StreamEvent.Frame<InvokeServerFrame> frame -> {
          Optional<T> read = act.apply(frame.frame());
          if (read.isPresent()) {
            return read.get();
          }
        }
      }
    }
  }

  /**
   * Tells the gateway this caller stops waiting and ends the stream, which leaves the call running.
   * Returns once the gateway closed the stream or the grace passed: dropping the stream earlier
   * resets it before the detach frame is written.
   */
  void detach() {
    conversation.detach();
    try {
      time.within(DETACH_GRACE, GRACE, drained());
    } catch (Time.Elapsed elapsed) {
      conversation.close();
    } catch (java.util.concurrent.ExecutionException neverFails) {
      throw new IllegalStateException(neverFails.getCause());
    }
  }

  private CompletableFuture<Void> drained() {
    return conversation
        .next()
        .thenCompose(event ->
            event instanceof StreamEvent.End<InvokeServerFrame>
                ? CompletableFuture.<Void>completedFuture(null)
                : drained());
  }

  private Optional<Read> act(InvokeServerFrame frame) {
    return switch (frame.getFrameCase()) {
      case KEEPALIVE -> Optional.empty();
      case ACCEPTED ->
          Optional.of(
              AcceptedCall.of(frame.getAccepted())
                  .fold(
                      call -> {
                        keepaliveInterval = call.keepaliveInterval();
                        return new Read.Accepted(call);
                      },
                      Read.Violated::new));
      case PROGRESS -> Optional.of(progress(frame.getProgress()));
      case FINAL ->
          Optional.of(
              frame.getFinal().getBranchesCount() == 0
                  ? new Read.Completed(Completion.ofFinal(frame.getFinal()))
                  : new Read.Decided(
                      Completion.ofFinal(frame.getFinal()), frame.getFinal().getBranchesList()));
      case MOVED ->
          Optional.of(new Read.Broken(new StreamBroken.Moved(frame.getMoved().getReason())));
      case ITEM -> unexpected(ProtocolViolation.FrameKind.ITEM);
      case CREDITS -> unexpected(ProtocolViolation.FrameKind.CREDITS);
      case BRANCH -> Optional.of(new Read.Branch(frame.getBranch()));
      case FRAME_NOT_SET -> Optional.of(new Read.Violated(ProtocolViolation.emptyFrame()));
    };
  }

  private Optional<StreamRead> actStreaming(InvokeServerFrame frame) {
    return switch (frame.getFrameCase()) {
      case KEEPALIVE -> Optional.empty();
      case ACCEPTED ->
          Optional.of(
              AcceptedCall.of(frame.getAccepted())
                  .fold(
                      call -> {
                        keepaliveInterval = call.keepaliveInterval();
                        return new StreamRead.Accepted(call);
                      },
                      StreamRead.Violated::new));
      case ITEM -> Optional.of(new StreamRead.Item(frame.getItem()));
      case CREDITS -> Optional.of(new StreamRead.Credits(frame.getCredits()));
      case FINAL -> Optional.of(new StreamRead.Final(Completion.ofFinal(frame.getFinal())));
      case MOVED ->
          Optional.of(new StreamRead.Broken(new StreamBroken.Moved(frame.getMoved().getReason())));
      case PROGRESS ->
          Optional.of(
              new StreamRead.Violated(
                  ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.PROGRESS)));
      case BRANCH ->
          Optional.of(
              new StreamRead.Violated(
                  ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.BRANCH)));
      case FRAME_NOT_SET -> Optional.of(new StreamRead.Violated(ProtocolViolation.emptyFrame()));
    };
  }

  private static Optional<Read> unexpected(ProtocolViolation.FrameKind kind) {
    return Optional.of(new Read.Violated(ProtocolViolation.unexpectedFrame(kind)));
  }

  private static Read progress(io.github.naharoo.ostrel.sdk.wire.Progress frame) {
    Optional<Integer> percent = Optional.empty();
    if (frame.hasPercent()) {
      long value = Integer.toUnsignedLong(frame.getPercent());
      if (value > 100) {
        return new Read.Violated(ProtocolViolation.progressOutOfRange(value));
      }
      percent = Optional.of((int) value);
    }
    Optional<Instant> at =
        frame.hasAt()
            ? Optional.of(
                Instant.ofEpochSecond(frame.getAt().getSeconds(), frame.getAt().getNanos()))
            : Optional.empty();
    return new Read.Progress(new ProgressReport(percent, frame.getMessage(), at));
  }

  /**
   * Why a stream ended with {@code status}. A status the transport made up because a connection
   * broke is a stream that closed: the gateway answered nothing.
   */
  private static StreamBroken brokenBy(RpcStatus status) {
    if (!status.writtenByGateway() || status.code() == RpcCode.OK) {
      return new StreamBroken.Closed();
    }
    return new StreamBroken.Rpc(status.code(), status.message());
  }
}
