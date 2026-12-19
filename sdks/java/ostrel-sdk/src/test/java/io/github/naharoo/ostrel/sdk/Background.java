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

  static <T> CompletableFuture<T> run(Supplier<T> work) {
    CompletableFuture<T> done = new CompletableFuture<>();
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
