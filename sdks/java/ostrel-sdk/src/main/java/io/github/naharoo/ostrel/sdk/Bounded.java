package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.function.Supplier;

/**
 * Work that is given up when a bound passes: it runs on a thread of its own so that the bound is a
 * timer of the client's {@link Time}, and the thread is interrupted when the bound passes first.
 */
final class Bounded {
  private Bounded() {}

  /**
   * The result of {@code work}, unless {@code bound} passes first.
   *
   * @throws Time.Elapsed if the bound passed first, after interrupting the work
   */
  static <T> T run(Time time, Wait wait, Duration bound, Supplier<T> work) {
    CompletableFuture<T> done = new CompletableFuture<>();
    Thread thread =
        Thread.ofVirtual()
            .name("ostrel-" + wait)
            .unstarted(() -> {
              try {
                done.complete(work.get());
              } catch (RuntimeException | Error failed) {
                done.completeExceptionally(failed);
              }
            });
    thread.start();
    try {
      return time.within(wait, bound, done);
    } catch (ExecutionException failed) {
      if (failed.getCause() instanceof RuntimeException runtime) {
        throw runtime;
      }
      if (failed.getCause() instanceof Error error) {
        throw error;
      }
      throw new IllegalStateException(failed.getCause());
    } catch (Time.Elapsed | Time.Interrupted stopped) {
      thread.interrupt();
      throw stopped;
    }
  }
}
