package io.github.naharoo.ostrel.sdk;

import java.util.concurrent.CompletableFuture;
import java.util.function.Supplier;

/** Blocking work given a virtual thread of its own, so a caller can wait on it as a future. */
final class Async {
  private Async() {}

  static <T> CompletableFuture<T> run(String name, Supplier<T> work) {
    CompletableFuture<T> done = new CompletableFuture<>();
    Thread.ofVirtual()
        .name(name)
        .start(() -> {
          try {
            done.complete(work.get());
          } catch (RuntimeException | Error failed) {
            done.completeExceptionally(failed);
          }
        });
    return done;
  }
}
