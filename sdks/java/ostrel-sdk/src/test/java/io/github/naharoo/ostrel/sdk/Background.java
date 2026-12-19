package io.github.naharoo.ostrel.sdk;

import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.function.Supplier;

/** Runs a blocking call of the client on a thread of its own so that a test can move the clock. */
final class Background {
  /** How long a test waits for something that must happen; it is reached only when a test fails. */
  static final long FAILURE_BOUND_SECONDS = 60;

  private Background() {}

  /** A future that knows the thread computing it. */
  private static final class Running<T> extends CompletableFuture<T> {
    private volatile Thread thread;
  }

  /**
   * Returns once the thread running {@code work} has parked, which is the moment everything it was
   * going to schedule before it blocked is scheduled: a test reads "no timer is pending" only after
   * it, so that the assertion cannot pass merely because the code had not got that far.
   */
  static void awaitParked(CompletableFuture<?> running) {
    Thread thread = ((Running<?>) running).thread;
    long deadline =
        System.nanoTime() + java.time.Duration.ofSeconds(FAILURE_BOUND_SECONDS).toNanos();
    while (thread.getState() != Thread.State.WAITING
        && thread.getState() != Thread.State.TIMED_WAITING) {
      if (running.isDone() || System.nanoTime() > deadline) {
        throw new AssertionError("the thread did not park: it is " + thread.getState());
      }
      Thread.onSpinWait();
    }
  }

  static <T> CompletableFuture<T> run(Supplier<T> work) {
    Running<T> done = new Running<>();
    Thread thread =
        new Thread(
            () -> {
              try {
                done.complete(work.get());
              } catch (Throwable failed) {
                done.completeExceptionally(failed);
              }
            },
            "test-background");
    thread.setDaemon(true);
    done.thread = thread;
    thread.start();
    return done;
  }

  static <T> T await(CompletableFuture<T> future) {
    try {
      return future.get(FAILURE_BOUND_SECONDS, TimeUnit.SECONDS);
    } catch (TimeoutException late) {
      throw new AssertionError("nothing happened in " + FAILURE_BOUND_SECONDS + "s", late);
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new AssertionError("interrupted", interrupted);
    } catch (ExecutionException failed) {
      if (failed.getCause() instanceof RuntimeException runtime) {
        throw runtime;
      }
      if (failed.getCause() instanceof Error error) {
        throw error;
      }
      throw new AssertionError(failed.getCause());
    }
  }
}
