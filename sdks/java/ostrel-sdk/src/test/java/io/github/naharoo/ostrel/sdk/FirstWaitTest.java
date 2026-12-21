package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTimeoutPreemptively;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import org.junit.jupiter.api.Test;

class FirstWaitTest {
  private static final Duration BOUND = Duration.ofSeconds(30);
  private static final Duration TEST_LIMIT = Duration.ofSeconds(20);

  @Test
  void workThatFinishedIsDoneWhenStartReturns() {
    AtomicBoolean done = new AtomicBoolean();

    assertTimeoutPreemptively(TEST_LIMIT, () -> FirstWait.start(() -> done.set(true), BOUND));

    assertTrue(done.get());
  }

  @Test
  void workThatWaitsHasRunUpToItsWaitWhenStartReturnsAndIsNotCutShort() throws Exception {
    for (int round = 0; round < 200; round++) {
      AtomicBoolean reachedItsWait = new AtomicBoolean();
      AtomicBoolean finished = new AtomicBoolean();
      CountDownLatch release = new CountDownLatch(1);
      CountDownLatch over = new CountDownLatch(1);

      assertTimeoutPreemptively(
          TEST_LIMIT,
          () ->
              FirstWait.start(
                  () -> {
                    reachedItsWait.set(true);
                    await(release);
                    finished.set(true);
                    over.countDown();
                  },
                  BOUND));

      assertTrue(reachedItsWait.get(), "round " + round);
      assertFalse(finished.get(), "round " + round);
      release.countDown();
      assertTrue(over.await(TEST_LIMIT.toSeconds(), TimeUnit.SECONDS));
      assertTrue(finished.get());
    }
  }

  @Test
  void workThatNeverWaitsIsLeftRunningOnceTheBoundIsOver() {
    AtomicBoolean stop = new AtomicBoolean();
    AtomicBoolean started = new AtomicBoolean();
    try {
      assertTimeoutPreemptively(
          TEST_LIMIT,
          () ->
              FirstWait.start(
                  () -> {
                    started.set(true);
                    while (!stop.get()) {
                      Thread.onSpinWait();
                    }
                  },
                  Duration.ofMillis(200)));

      assertTrue(started.get());
    } finally {
      stop.set(true);
    }
  }

  private static void await(CountDownLatch latch) {
    try {
      latch.await();
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
    }
  }
}
