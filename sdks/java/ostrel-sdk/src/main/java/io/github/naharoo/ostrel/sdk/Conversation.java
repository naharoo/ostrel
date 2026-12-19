package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import java.util.function.Supplier;

/** One {@code Invoke} or {@code Attach} stream as its caller reads it. */
final class Conversation {
  private final Supplier<CompletableFuture<StreamEvent<InvokeServerFrame>>> frames;
  private final Runnable detach;
  private final Runnable close;
  private final Generation generation;
  private final Consumer<InvokeClientFrame> writer;
  private final AtomicBoolean closed = new AtomicBoolean();

  Conversation(
      Supplier<CompletableFuture<StreamEvent<InvokeServerFrame>>> frames,
      Runnable detach,
      Runnable close,
      Generation generation,
      Consumer<InvokeClientFrame> writer) {
    this.frames = frames;
    this.detach = detach;
    this.close = close;
    this.generation = generation;
    this.writer = writer;
  }

  Conversation(
      Supplier<CompletableFuture<StreamEvent<InvokeServerFrame>>> frames,
      Runnable detach,
      Runnable close,
      Generation generation) {
    this(
        frames,
        detach,
        close,
        generation,
        frame -> {
          throw new UnsupportedOperationException("a request-response call writes only its header");
        });
  }

  /**
   * Writes a frame to the stream, after the header: the items, grants, half-close and cancel of a
   * streaming call. A frame written to a stream already closed is dropped, as the call it belonged
   * to is over.
   */
  void write(InvokeClientFrame frame) {
    writer.accept(frame);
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

  /** Drops the stream, which a node reads as the caller leaving. Dropping it again does nothing. */
  void close() {
    if (closed.compareAndSet(false, true)) {
      close.run();
    }
  }
}
