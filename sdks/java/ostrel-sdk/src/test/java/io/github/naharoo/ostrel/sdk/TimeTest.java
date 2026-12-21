package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.time.Instant;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicReference;
import org.junit.jupiter.api.Test;

class TimeTest {
  private static final Wait WAIT = Wait.named("test-wait");
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final Duration GRACE = Duration.ofSeconds(30);

  @Test
  void aTimeReadsTheSourceItWasMadeFrom() {
    ManualTime clock = ManualTime.startingAt(WALL);
    Time time = clock.time();

    clock.advance(Duration.ofSeconds(7));

    assertEquals(Moment.afterStart(Duration.ofSeconds(7)), time.now());
    assertEquals(WALL.plusSeconds(7), time.wall());
  }

  @Test
  void aWallReadingGivenToATimeReplacesTheSourcesOwn() {
    ManualTime clock = ManualTime.startingAt(WALL);
    Instant fixed = Instant.parse("2030-01-01T00:00:00Z");

    Time time = clock.time().withWall(() -> fixed);

    assertEquals(fixed, time.wall());
    assertEquals(Moment.START, time.now());
  }

  @Test
  void sleepingBlocksTheThreadUntilTheClockHasMovedThatFar() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    AtomicReference<Moment> woke = new AtomicReference<>();
    Thread sleeper =
        Thread.ofVirtual()
            .start(() -> {
              clock.time().sleep(WAIT, Duration.ofSeconds(10));
              woke.set(clock.now());
            });

    clock.awaitAsleep(WAIT, 1);
    assertEquals(null, woke.get());
    clock.advance(Duration.ofSeconds(10));
    sleeper.join(GRACE);

    assertEquals(Moment.afterStart(Duration.ofSeconds(10)), woke.get());
  }

  @Test
  void sleepingUntilAMomentUsesThatMoment() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    clock.advance(Duration.ofSeconds(4));
    Thread sleeper =
        Thread.ofVirtual()
            .start(() -> clock.time().sleepUntil(WAIT, Moment.afterStart(Duration.ofSeconds(9))));

    clock.awaitAsleep(WAIT, 1);
    clock.advance(Duration.ofSeconds(5));
    sleeper.join(GRACE);

    assertFalse(sleeper.isAlive());
  }

  @Test
  void anInterruptedSleepRestoresTheFlagAndSaysSo() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    AtomicReference<Throwable> thrown = new AtomicReference<>();
    AtomicReference<Boolean> flag = new AtomicReference<>();
    Thread sleeper =
        Thread.ofVirtual()
            .start(() -> {
              try {
                clock.time().sleep(WAIT, Duration.ofSeconds(10));
              } catch (Time.Interrupted interrupted) {
                thrown.set(interrupted);
                flag.set(Thread.currentThread().isInterrupted());
              }
            });

    clock.awaitAsleep(WAIT, 1);
    sleeper.interrupt();
    sleeper.join(GRACE);

    assertEquals(
        "the thread was interrupted while it waited on test-wait", thrown.get().getMessage());
    assertEquals(true, flag.get());
    assertEquals(0, clock.asleep(WAIT));
  }

  @Test
  void aFutureThatCompletesBeforeTheBoundIsReturnedAndTheBoundIsDropped() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer = new CompletableFuture<>();
    answer.complete("answered");

    String value = clock.time().within(WAIT, Duration.ofSeconds(5), answer);

    assertEquals("answered", value);
    assertEquals(1, clock.started(WAIT));
    assertEquals(0, clock.asleep(WAIT));
  }

  @Test
  void aFutureAlreadyCompleteWhenWithinIsEnteredStillHasItsTimerArmedAndThenDropped()
      throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer = CompletableFuture.completedFuture("answered");

    String value = clock.time().within(WAIT, Duration.ofSeconds(5), answer);

    assertEquals("answered", value);
    assertEquals(1, clock.started(WAIT));
    assertEquals(0, clock.asleep(WAIT));
  }

  @Test
  void aFutureAlreadyFailedWhenWithinIsEnteredStillHasItsTimerArmedAndThenDropped() {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer =
        CompletableFuture.failedFuture(new IllegalStateException("broke"));

    assertThrows(
        java.util.concurrent.ExecutionException.class,
        () -> clock.time().within(WAIT, Duration.ofSeconds(5), answer));

    assertEquals(1, clock.started(WAIT));
    assertEquals(0, clock.asleep(WAIT));
  }

  @Test
  void aFutureThatIsStillOpenWhenTheBoundPassesElapses() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer = new CompletableFuture<>();
    AtomicReference<Throwable> thrown = new AtomicReference<>();
    Thread waiter =
        Thread.ofVirtual()
            .start(() -> {
              try {
                clock.time().within(WAIT, Duration.ofSeconds(5), answer);
              } catch (Time.Elapsed elapsed) {
                thrown.set(elapsed);
              } catch (java.util.concurrent.ExecutionException failed) {
                thrown.set(failed);
              }
            });

    clock.awaitAsleep(WAIT, 1);
    clock.advance(Duration.ofSeconds(5));
    waiter.join(GRACE);

    assertTrue(thrown.get() instanceof Time.Elapsed);
    assertEquals("test-wait ended before what it bounded did", thrown.get().getMessage());
    assertFalse(answer.isDone());
  }

  @Test
  void aFutureThatFailsFailsTheWaitWithItsCause() {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer =
        CompletableFuture.failedFuture(new IllegalStateException("broke"));

    java.util.concurrent.ExecutionException failed =
        assertThrows(
            java.util.concurrent.ExecutionException.class,
            () -> clock.time().within(WAIT, Duration.ofSeconds(5), answer));

    assertEquals("broke", failed.getCause().getMessage());
  }

  @Test
  void aFutureThatCompletesWhileTheWaiterSleepsEndsTheWaitAndCancelsTheTimer() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer = new CompletableFuture<>();
    AtomicReference<String> value = new AtomicReference<>();
    Thread waiter =
        Thread.ofVirtual()
            .start(() -> {
              try {
                value.set(clock.time().within(WAIT, Duration.ofSeconds(5), answer));
              } catch (Exception unexpected) {
                value.set(unexpected.toString());
              }
            });

    clock.awaitAsleep(WAIT, 1);
    answer.complete("late but in time");
    waiter.join(GRACE);

    assertEquals("late but in time", value.get());
    assertEquals(0, clock.asleep(WAIT));
    assertEquals(0, clock.ended(WAIT));
  }

  @Test
  void anAnswerAlreadyThereWinsAgainstABoundOfZero() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer = CompletableFuture.completedFuture("answered");

    String value = clock.time().within(WAIT, Duration.ZERO, answer);

    assertEquals("answered", value);
    assertEquals(1, clock.started(WAIT));
    assertEquals(1, clock.ended(WAIT));
  }

  @Test
  void aWithinInterruptedWhileItWaitsDropsItsTimerRestoresTheFlagAndSaysSo() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<String> answer = new CompletableFuture<>();
    AtomicReference<Throwable> thrown = new AtomicReference<>();
    AtomicReference<Boolean> flag = new AtomicReference<>();
    Thread waiter =
        Thread.ofVirtual()
            .start(() -> {
              try {
                clock.time().within(WAIT, Duration.ofSeconds(5), answer);
              } catch (Time.Interrupted interrupted) {
                thrown.set(interrupted);
                flag.set(Thread.currentThread().isInterrupted());
              } catch (java.util.concurrent.ExecutionException unexpected) {
                thrown.set(unexpected);
              }
            });

    clock.awaitAsleep(WAIT, 1);
    waiter.interrupt();
    waiter.join(GRACE);

    assertTrue(thrown.get() instanceof Time.Interrupted);
    assertEquals(
        "the thread was interrupted while it waited on test-wait", thrown.get().getMessage());
    assertEquals(true, flag.get());
    assertEquals(0, clock.asleep(WAIT));
    assertFalse(answer.isDone());
  }

  /** A time whose every timer is {@code timer}. */
  private static Time timersOf(CompletableFuture<Void> timer) {
    return new Time(
        new Time.Source() {
          @Override
          public Moment now() {
            return Moment.START;
          }

          @Override
          public Instant wall() {
            return WALL;
          }

          @Override
          public CompletableFuture<Void> sleepUntil(Wait wait, Moment moment) {
            return timer;
          }
        });
  }

  @Test
  void aTimerThatFailsWhileTheAnswerIsPendingFailsTheWaitWithTheTimersCause() {
    CompletableFuture<Void> timer =
        CompletableFuture.failedFuture(new IllegalStateException("timer broke"));
    CompletableFuture<String> answer = new CompletableFuture<>();

    java.util.concurrent.ExecutionException failed =
        assertThrows(
            java.util.concurrent.ExecutionException.class,
            () -> timersOf(timer).within(WAIT, Duration.ofSeconds(5), answer));

    assertEquals("timer broke", failed.getCause().getMessage());
    assertFalse(answer.isDone());
  }

  @Test
  void anAnswerThatLandsWhileTheTimerFailsStillWins() throws Exception {
    CompletableFuture<Void> timer =
        CompletableFuture.failedFuture(new IllegalStateException("timer broke"));
    CompletableFuture<String> answer =
        new CompletableFuture<>() {
          @Override
          public boolean isDone() {
            complete("answered");
            return super.isDone();
          }
        };

    String value = timersOf(timer).within(WAIT, Duration.ofSeconds(5), answer);

    assertEquals("answered", value);
  }

  @Test
  void theRuntimeTimersHoldNothingOnceAnAnswerHasDroppedItsBound() throws Exception {
    java.util.concurrent.ScheduledThreadPoolExecutor timers = Time.timerExecutor();
    try {
      Time time = Time.runtime(timers);
      CompletableFuture<String> answer = CompletableFuture.completedFuture("answered");

      String value = time.within(WAIT, Duration.ofHours(1), answer);

      assertEquals("answered", value);
      assertTrue(
          timers.getQueue().isEmpty(), "a cancelled timer stayed queued: " + timers.getQueue());
    } finally {
      timers.shutdownNow();
    }
  }

  @Test
  void theRuntimeTimeReadsAMonotonicClock() {
    Time time = Time.runtime();

    Moment first = time.now();
    Moment second = time.now();

    assertTrue(second.compareTo(first) >= 0);
  }

  @Test
  void theRuntimeTimeEndsAWaitForAMomentThatHasPassedAtOnce() throws Exception {
    Time time = Time.runtime();

    time.sleepUntil(WAIT, Moment.START);
    time.sleep(WAIT, Duration.ZERO);
  }
}
