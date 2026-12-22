package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.time.Instant;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.function.Supplier;

/** The only place the client reads the time or waits on it, so that a test moves it by hand. */
final class Time {
  private static final ScheduledExecutorService TIMERS = timerExecutor();

  /**
   * The single daemon thread every runtime timer runs on. A cancelled timer leaves its queue at
   * once, since one is armed and dropped per frame.
   */
  static ScheduledThreadPoolExecutor timerExecutor() {
    ScheduledThreadPoolExecutor timers =
        new ScheduledThreadPoolExecutor(
            1,
            task -> {
              Thread timer = new Thread(task, "ostrel-timers");
              timer.setDaemon(true);
              return timer;
            });
    timers.setRemoveOnCancelPolicy(true);
    return timers;
  }

  /** Where the time and the waits come from. */
  interface Source {
    Moment now();

    Instant wall();

    /**
     * A future that completes when the monotonic clock reaches {@code moment}; cancelling it drops
     * the wait.
     */
    CompletableFuture<Void> sleepUntil(Wait wait, Moment moment);
  }

  /** The thread was interrupted while it waited. */
  static final class Interrupted extends RuntimeException {
    private static final long serialVersionUID = 1L;

    Interrupted(Wait wait) {
      super("the thread was interrupted while it waited on " + wait);
    }
  }

  /** A wait that bounded something ended before that did. */
  static final class Elapsed extends RuntimeException {
    private static final long serialVersionUID = 1L;

    Elapsed(Wait wait) {
      super(wait + " ended before what it bounded did");
    }
  }

  private final Source source;
  private final Supplier<Instant> wall;

  Time(Source source) {
    this(source, source::wall);
  }

  private Time(Source source, Supplier<Instant> wall) {
    this.source = source;
    this.wall = wall;
  }

  /** The time of the running process. */
  static Time runtime() {
    return runtime(TIMERS);
  }

  /** The time of the running process, its timers scheduled on {@code timers}. */
  static Time runtime(ScheduledExecutorService timers) {
    long origin = System.nanoTime();
    return new Time(
        new Source() {
          @Override
          public Moment now() {
            return Moment.afterStart(Duration.ofNanos(System.nanoTime() - origin));
          }

          @Override
          public Instant wall() {
            return Instant.now();
          }

          @Override
          @SuppressWarnings("FutureReturnValueIgnored")
          public CompletableFuture<Void> sleepUntil(Wait wait, Moment moment) {
            Duration remaining = moment.since(now());
            if (remaining.isZero()) {
              return CompletableFuture.completedFuture(null);
            }
            CompletableFuture<Void> sleep = new CompletableFuture<>();
            ScheduledFuture<?> timer =
                timers.schedule(
                    () -> sleep.complete(null), remaining.toNanos(), TimeUnit.NANOSECONDS);
            sleep.whenComplete((done, failure) -> timer.cancel(false));
            return sleep;
          }
        });
  }

  /** This time reading the wall clock from {@code wall}. */
  Time withWall(Supplier<Instant> wall) {
    return new Time(source, wall);
  }

  Moment now() {
    return source.now();
  }

  Instant wall() {
    return wall.get();
  }

  /**
   * A timer that completes when {@code moment} comes, named {@code wait}. The caller cancels it
   * when what it bounded ended first.
   */
  CompletableFuture<Void> timer(Wait wait, Moment moment) {
    return source.sleepUntil(wait, moment);
  }

  /** Blocks the thread for {@code span}. */
  void sleep(Wait wait, Duration span) {
    sleepUntil(wait, now().plus(span));
  }

  /** Blocks the thread until {@code moment}. */
  void sleepUntil(Wait wait, Moment moment) {
    CompletableFuture<Void> sleep = source.sleepUntil(wait, moment);
    try {
      sleep.get();
    } catch (InterruptedException interrupted) {
      sleep.cancel(false);
      Thread.currentThread().interrupt();
      throw new Interrupted(wait);
    } catch (ExecutionException neverFails) {
      throw new IllegalStateException(neverFails.getCause());
    }
  }

  /** The value of {@code future}, unless {@code bound} passes first. */
  <T> T within(Wait wait, Duration bound, CompletableFuture<T> future) throws ExecutionException {
    CompletableFuture<Void> timer = source.sleepUntil(wait, now().plus(bound));
    try {
      CompletableFuture.anyOf(future, timer).get();
    } catch (InterruptedException interrupted) {
      timer.cancel(false);
      Thread.currentThread().interrupt();
      throw new Interrupted(wait);
    } catch (ExecutionException timerFailed) {
      if (!future.isDone()) {
        throw timerFailed;
      }
    }
    if (!future.isDone()) {
      throw new Elapsed(wait);
    }
    timer.cancel(false);
    try {
      return future.get();
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new Interrupted(wait);
    }
  }
}
