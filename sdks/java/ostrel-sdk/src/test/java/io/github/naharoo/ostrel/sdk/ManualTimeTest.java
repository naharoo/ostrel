package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.time.Instant;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

@SuppressWarnings("FutureReturnValueIgnored")
class ManualTimeTest {
  private static final Wait SLEEP = Wait.named("test-sleep");
  private static final Wait OTHER = Wait.named("test-other");
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");

  @Test
  void aNewClockStandsAtTheStartOnTheWallTimeItWasGiven() {
    ManualTime clock = ManualTime.startingAt(WALL);

    assertEquals(Moment.START, clock.now());
    assertEquals(WALL, clock.wall());
  }

  @Test
  void advancingMovesBothReadingsByTheSameSpan() {
    ManualTime clock = ManualTime.startingAt(WALL);

    clock.advance(Duration.ofSeconds(90));

    assertEquals(Moment.afterStart(Duration.ofSeconds(90)), clock.now());
    assertEquals(WALL.plusSeconds(90), clock.wall());
  }

  @Test
  void aWaitIsAsleepUntilTheClockReachesItsMoment() {
    ManualTime clock = ManualTime.startingAt(WALL);

    CompletableFuture<Void> sleep =
        clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(10)));

    assertFalse(sleep.isDone());
    assertEquals(1, clock.asleep(SLEEP));
    clock.advance(Duration.ofSeconds(9));
    assertFalse(sleep.isDone());
    assertEquals(1, clock.asleep(SLEEP));
    clock.advance(Duration.ofSeconds(1));
    assertTrue(sleep.isDone());
    assertEquals(0, clock.asleep(SLEEP));
  }

  @Test
  void aWaitIsCountedAsStartedWhenItIsAskedForAndAsEndedWhenItRanToItsEnd() {
    ManualTime clock = ManualTime.startingAt(WALL);

    clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(1)));

    assertEquals(1, clock.started(SLEEP));
    assertEquals(0, clock.ended(SLEEP));
    clock.advance(Duration.ofSeconds(1));
    assertEquals(1, clock.ended(SLEEP));
  }

  @Test
  void aWaitForAMomentThatHasPassedEndsAtOnceAndIsNeverAsleep() {
    ManualTime clock = ManualTime.startingAt(WALL);
    clock.advance(Duration.ofSeconds(5));

    CompletableFuture<Void> sleep =
        clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(5)));

    assertTrue(sleep.isDone());
    assertEquals(0, clock.asleep(SLEEP));
    assertEquals(1, clock.started(SLEEP));
    assertEquals(1, clock.ended(SLEEP));
  }

  @Test
  void aWaitThatWasCancelledIsNoLongerAsleepAndNeverEnded() {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<Void> sleep =
        clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(10)));

    sleep.cancel(false);
    clock.advance(Duration.ofSeconds(10));

    assertEquals(0, clock.asleep(SLEEP));
    assertEquals(1, clock.started(SLEEP));
    assertEquals(0, clock.ended(SLEEP));
  }

  @Test
  void waitsAreCountedEachByItsOwnName() {
    ManualTime clock = ManualTime.startingAt(WALL);

    clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(1)));
    clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(2)));
    clock.sleepUntil(OTHER, Moment.afterStart(Duration.ofSeconds(3)));

    assertEquals(2, clock.asleep(SLEEP));
    assertEquals(1, clock.asleep(OTHER));
    clock.advance(Duration.ofSeconds(1));
    assertEquals(1, clock.asleep(SLEEP));
    assertEquals(1, clock.asleep(OTHER));
  }

  @Test
  void aMoveCompletesEveryWaitItPassesInTheOrderOfTheirMoments() {
    ManualTime clock = ManualTime.startingAt(WALL);
    java.util.List<String> order = new java.util.ArrayList<>();
    clock
        .sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(3)))
        .thenRun(() -> order.add("three"));
    clock
        .sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(1)))
        .thenRun(() -> order.add("one"));
    clock
        .sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(2)))
        .thenRun(() -> order.add("two"));

    clock.advance(Duration.ofSeconds(10));

    assertEquals(java.util.List.of("one", "two", "three"), order);
  }

  @Test
  void aNegativeMoveIsRefused() {
    ManualTime clock = ManualTime.startingAt(WALL);

    IllegalArgumentException refused =
        assertThrows(IllegalArgumentException.class, () -> clock.advance(Duration.ofSeconds(-1)));

    assertEquals("a clock moves forward, not by PT-1S", refused.getMessage());
  }

  @Test
  void awaitingAsleepReturnsOnceTheWaitsAreAsleepAndFailsSayingWhatItSawOtherwise() {
    ManualTime clock = ManualTime.startingAt(WALL);
    clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(1)));

    clock.awaitAsleep(SLEEP, 1);
    AssertionError missing =
        assertThrows(
            AssertionError.class, () -> clock.awaitAsleep(SLEEP, 2, Duration.ofMillis(50)));

    assertEquals(
        "expected 2 sleeping on test-sleep, last saw 1 (started 1, ended 0)", missing.getMessage());
  }

  @Test
  void awaitingAsleepWakesWhenAnotherThreadStartsTheWait() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    Thread sleeper =
        Thread.ofVirtual()
            .start(() -> clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(1))));

    clock.awaitAsleep(SLEEP, 1);

    sleeper.join(Duration.ofSeconds(30));
    assertEquals(1, clock.asleep(SLEEP));
  }

  @Test
  void aWaitThatHasNotBeenWokenIsPendingAtTheMomentItWasSetForAndNoWaitWokenIs() {
    ManualTime clock = ManualTime.startingAt(WALL);
    Moment tenSeconds = Moment.afterStart(Duration.ofSeconds(10));
    Moment fourSeconds = Moment.afterStart(Duration.ofSeconds(4));

    clock.sleepUntil(SLEEP, tenSeconds);
    clock.sleepUntil(SLEEP, fourSeconds);
    clock.sleepUntil(OTHER, tenSeconds);

    assertEquals(java.util.List.of(fourSeconds, tenSeconds), clock.pending(SLEEP));
    clock.advance(Duration.ofSeconds(4));
    assertEquals(java.util.List.of(tenSeconds), clock.pending(SLEEP));
    assertEquals(java.util.List.of(tenSeconds), clock.pending(OTHER));
    clock.advance(Duration.ofSeconds(6));
    assertEquals(java.util.List.of(), clock.pending(SLEEP));
  }

  @Test
  void aWaitCancelledIsNoLongerPending() {
    ManualTime clock = ManualTime.startingAt(WALL);
    CompletableFuture<Void> sleep =
        clock.sleepUntil(SLEEP, Moment.afterStart(Duration.ofSeconds(10)));

    sleep.cancel(false);

    assertEquals(java.util.List.of(), clock.pending(SLEEP));
  }
}
