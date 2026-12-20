package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.time.Instant;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.CompletableFuture;

/**
 * The clock of the conformance driver: it stands still until {@link #advance} moves it, and counts
 * per name the waits that began, are asleep and ended.
 */
final class ConformanceClock implements Time.Source {
  private record Sleeper(String name, Moment moment, CompletableFuture<Void> future) {}

  private final Instant origin = Instant.parse("2030-01-01T00:00:00Z");
  private final List<Sleeper> sleepers = new ArrayList<>();
  private final Map<String, Integer> began = new HashMap<>();
  private final Map<String, Integer> beganSinceAdvance = new HashMap<>();
  private final Map<String, Integer> ended = new HashMap<>();
  private Moment now = Moment.START;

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
    String name = wait.toString();
    CompletableFuture<Void> future = new CompletableFuture<>();
    synchronized (this) {
      began.merge(name, 1, Integer::sum);
      beganSinceAdvance.merge(name, 1, Integer::sum);
      if (moment.compareTo(now) <= 0) {
        ended.merge(name, 1, Integer::sum);
        future.complete(null);
        notifyAll();
        return future;
      }
      Sleeper sleeper = new Sleeper(name, moment, future);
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

  /** Moves the clock and wakes every timer it reaches, in the order of their moments. */
  void advance(Duration span) {
    List<Sleeper> due;
    synchronized (this) {
      now = now.plus(span);
      beganSinceAdvance.clear();
      due =
          new ArrayList<>(sleepers.stream().filter(one -> one.moment.compareTo(now) <= 0).toList());
      due.sort((first, second) -> first.moment.compareTo(second.moment));
      for (Sleeper sleeper : due) {
        sleepers.remove(sleeper);
        ended.merge(sleeper.name, 1, Integer::sum);
      }
      notifyAll();
    }
    for (Sleeper sleeper : due) {
      sleeper.future.complete(null);
    }
  }

  synchronized long elapsedMillis() {
    return now.sinceStart().toMillis();
  }

  /**
   * Returns once {@code count} timers named {@code name} are asleep, or {@code count} began since
   * the last advance and none is asleep (a wait of no time is never asleep).
   */
  synchronized void settled(String name, int count) throws InterruptedException {
    while (!(asleep(name) >= count
        || (beganSinceAdvance.getOrDefault(name, 0) >= count && asleep(name) == 0))) {
      wait();
    }
  }

  /** Returns once {@code count} timers named {@code name} have begun in all. */
  synchronized void begun(String name, int count) throws InterruptedException {
    while (began.getOrDefault(name, 0) < count) {
      wait();
    }
  }

  synchronized int asleep(String name) {
    return (int) sleepers.stream().filter(one -> one.name.equals(name)).count();
  }

  synchronized int ended(String name) {
    return ended.getOrDefault(name, 0);
  }

  synchronized Map<String, Map<String, Integer>> waits() {
    Map<String, Integer> asleep = new TreeMap<>();
    for (Sleeper sleeper : sleepers) {
      asleep.merge(sleeper.name, 1, Integer::sum);
    }
    Map<String, Map<String, Integer>> all = new TreeMap<>();
    all.put("asleep", asleep);
    all.put("began", new TreeMap<>(began));
    all.put("ended", new TreeMap<>(ended));
    return all;
  }
}
