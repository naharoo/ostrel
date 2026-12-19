package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.time.Instant;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;

/**
 * A clock a test moves by hand, counting the waits it was asked for, so that a test orders on
 * conditions.
 */
final class ManualTime implements Time.Source {
  private static final Duration PATIENCE = Duration.ofSeconds(30);

  private record Sleeper(Wait named, Moment moment, CompletableFuture<Void> future) {}

  private final Instant origin;
  private final List<Sleeper> sleepers = new ArrayList<>();
  private final Map<Wait, Integer> started = new HashMap<>();
  private final Map<Wait, Integer> ended = new HashMap<>();
  private Moment now = Moment.START;

  private ManualTime(Instant origin) {
    this.origin = origin;
  }

  static ManualTime startingAt(Instant wall) {
    return new ManualTime(wall);
  }

  Time time() {
    return new Time(this);
  }

  @Override
  public synchronized Moment now() {
    return now;
  }

  @Override
  public synchronized Instant wall() {
    return origin.plus(now.sinceStart());
  }

  @Override
  @SuppressWarnings("FutureReturnValueIgnored")
  public CompletableFuture<Void> sleepUntil(Wait wait, Moment moment) {
    CompletableFuture<Void> future = new CompletableFuture<>();
    synchronized (this) {
      started.merge(wait, 1, Integer::sum);
      if (moment.compareTo(now) <= 0) {
        ended.merge(wait, 1, Integer::sum);
        future.complete(null);
        notifyAll();
        return future;
      }
      Sleeper sleeper = new Sleeper(wait, moment, future);
      sleepers.add(sleeper);
      notifyAll();
      future.whenComplete((done, failure) -> {
        synchronized (this) {
          sleepers.remove(sleeper);
          notifyAll();
        }
      });
    }
    return future;
  }

  void advance(Duration span) {
    if (span.isNegative()) {
      throw new IllegalArgumentException("a clock moves forward, not by " + span);
    }
    List<Sleeper> due;
    synchronized (this) {
      now = now.plus(span);
      due =
          new ArrayList<>(
              sleepers.stream().filter(sleeper -> sleeper.moment.compareTo(now) <= 0).toList());
      due.sort((first, second) -> first.moment.compareTo(second.moment));
      for (Sleeper sleeper : due) {
        sleepers.remove(sleeper);
        ended.merge(sleeper.named, 1, Integer::sum);
      }
      notifyAll();
    }
    for (Sleeper sleeper : due) {
      sleeper.future.complete(null);
    }
  }

  synchronized int asleep(Wait wait) {
    return (int) sleepers.stream().filter(sleeper -> sleeper.named.equals(wait)).count();
  }

  /**
   * The moments the waits named {@code wait} that have not yet been woken are set for, earliest
   * first. A test that asserts a timer has not fired reads this first, so that "not yet" is proved
   * against the moment the timer was set for and not against a timer that was never set.
   */
  synchronized List<Moment> pending(Wait wait) {
    return sleepers.stream()
        .filter(sleeper -> sleeper.named.equals(wait))
        .map(Sleeper::moment)
        .sorted()
        .toList();
  }

  synchronized int started(Wait wait) {
    return started.getOrDefault(wait, 0);
  }

  synchronized int ended(Wait wait) {
    return ended.getOrDefault(wait, 0);
  }

  /**
   * Returns once the waits named {@code wait} that are pending are exactly the ones set for {@code
   * moments}; fails after the patience of real time. A test that moves the clock next knows both
   * that the timer exists and which moment it is set for.
   */
  synchronized void awaitPending(Wait wait, Moment... moments) {
    List<Moment> expected = List.of(moments);
    long deadline = System.nanoTime() + PATIENCE.toNanos();
    while (!pending(wait).equals(expected)) {
      long remaining = deadline - System.nanoTime();
      if (remaining <= 0) {
        throw new AssertionError(
            "expected %s pending on %s, last saw %s".formatted(expected, wait, pending(wait)));
      }
      try {
        wait(remaining / 1_000_000, (int) (remaining % 1_000_000));
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted while waiting for " + wait, interrupted);
      }
    }
  }

  void awaitAsleep(Wait wait, int count) {
    awaitAsleep(wait, count, PATIENCE);
  }

  /**
   * Returns once {@code count} waits named {@code wait} are asleep; fails after {@code patience} of
   * real time.
   */
  synchronized void awaitAsleep(Wait wait, int count, Duration patience) {
    long deadline = System.nanoTime() + patience.toNanos();
    while (asleep(wait) < count) {
      long remaining = deadline - System.nanoTime();
      if (remaining <= 0) {
        throw new AssertionError(
            "expected %d sleeping on %s, last saw %d (started %d, ended %d)"
                .formatted(count, wait, asleep(wait), started(wait), ended(wait)));
      }
      try {
        wait(remaining / 1_000_000, (int) (remaining % 1_000_000));
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted while waiting for " + wait, interrupted);
      }
    }
  }
}
