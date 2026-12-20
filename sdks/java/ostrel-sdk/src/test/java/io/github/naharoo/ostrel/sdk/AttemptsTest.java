package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.ExchangePattern;
import io.github.naharoo.ostrel.sdk.wire.Invocation;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class AttemptsTest {
  private static final String OP = "a.v1.S/M";
  private static final String CALL = Invoking.CALL;

  /**
   * A clock whose timers never fire, so that only what Attempts decides itself can stop a handler.
   */
  private static Time timersThatNeverFire() {
    ManualTime manual = ManualTime.startingAt(Instant.parse("2026-12-19T10:00:00Z"));
    return new Time(
        new Time.Source() {
          @Override
          public Moment now() {
            return manual.now();
          }

          @Override
          public Instant wall() {
            return manual.wall();
          }

          @Override
          public CompletableFuture<Void> sleepUntil(Wait wait, Moment moment) {
            return new CompletableFuture<>();
          }
        });
  }

  private static Invoked invoked(Invocation.Builder invocation) {
    return ((Served.Invocation) Invocations.read(invocation.build())).invoked();
  }

  private static CompletableFuture<Boolean> stoppedAtItsFirstStep(
      Attempts attempts, Invocation.Builder invocation) {
    CompletableFuture<Boolean> stopped = new CompletableFuture<>();
    HandlerEntry probing =
        HandlerEntry.rawUnary(
            OP,
            (ctx, request) -> {
              stopped.complete(ctx.cancellation().isPresent());
              return request;
            });
    assertTrue(attempts.start(invoked(invocation), probing));
    return stopped;
  }

  /** Returns once that many handlers ended, each after it queued its end for the responder. */
  private static void awaitEnded(Attempts attempts, int count) {
    long deadline =
        System.nanoTime() + Duration.ofSeconds(Background.FAILURE_BOUND_SECONDS).toNanos();
    while (attempts.handlersEnded() < count) {
      if (System.nanoTime() > deadline) {
        throw new AssertionError(
            "expected " + count + " handlers ended, saw " + attempts.handlersEnded());
      }
      Thread.onSpinWait();
    }
  }

  @Test
  void aHandlerWhoseTimeLeftIsZeroIsStoppedForItsDeadlineBeforeItRunsAndNoTimerIsSetForIt() {
    Attempts attempts = new Attempts(timersThatNeverFire(), () -> {});
    CompletableFuture<Boolean> stopped =
        stoppedAtItsFirstStep(
            attempts,
            Invoking.unary(CALL, 1, "x").setOp(OP).setTimeLeft(Frames.duration(Duration.ZERO)));
    assertTrue(Background.await(stopped), "the handler was already told its deadline passed");
  }

  @Test
  void aHandlerWithTimeLeftIsNotStoppedBeforeItsTimerFires() {
    Attempts attempts = new Attempts(timersThatNeverFire(), () -> {});
    CompletableFuture<Boolean> stopped =
        stoppedAtItsFirstStep(
            attempts,
            Invoking.unary(CALL, 1, "x")
                .setOp(OP)
                .setTimeLeft(Frames.duration(Duration.ofSeconds(5))));
    assertFalse(Background.await(stopped));
  }

  @Test
  void aResultWaitsWhileTheItemsOfItsStreamAreNotWrittenAndIsDueAfterThem() {
    CompletableFuture<Void> woke = new CompletableFuture<>();
    Attempts attempts = new Attempts(timersThatNeverFire(), () -> woke.complete(null));
    HandlerEntry sending =
        HandlerEntry.rawStreaming(
            OP,
            Op.Pattern.REQUEST_STREAM,
            (ctx, request, incoming, outgoing) -> {
              outgoing.send(ByteString.copyFromUtf8("x"));
              outgoing.send(ByteString.copyFromUtf8("y"));
              return new byte[0];
            });
    assertTrue(
        attempts.start(
            invoked(
                Invoking.stream(
                    CALL, 1, OP, ExchangePattern.REQUEST_STREAM, ByteString.copyFromUtf8("r"), 3)),
            sending));
    awaitEnded(attempts, 1);
    attempts.collectFinished();
    assertEquals(List.of(), attempts.dueResults(), "two items are not written yet");
    assertEquals(2, attempts.takeStreamFrames(10).size());
    assertEquals(1, attempts.dueResults().size());
    assertEquals(List.of(), attempts.dueResults(), "and a result is due once");
  }
}
