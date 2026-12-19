package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import java.util.concurrent.CompletableFuture;
import java.util.function.Supplier;

/** One {@code Invoke} or {@code Attach} stream as its caller reads it. */
final class Conversation {
  private final Supplier<CompletableFuture<StreamEvent<InvokeServerFrame>>> frames;
  private final Runnable detach;
  private final Runnable close;
  private final Generation generation;

  Conversation(
      Supplier<CompletableFuture<StreamEvent<InvokeServerFrame>>> frames,
      Runnable detach,
      Runnable close,
      Generation generation) {
    this.frames = frames;
    this.detach = detach;
    this.close = close;
    this.generation = generation;
  }

  /** The next frame of the stream, or its end. */
  CompletableFuture<StreamEvent<InvokeServerFrame>> next() {
    return frames.get();
  }

  /** The connection the stream runs on. */
  Generation generation() {
    return generation;
  }

  /**
   * Tells the node this caller stops waiting, which leaves the call running, and ends the request
   * side of the stream so that the node ends the other.
   */
  void detach() {
    detach.run();
  }

  /** Drops the stream, which a node reads as the caller leaving. */
  void close() {
    close.run();
  }
}
