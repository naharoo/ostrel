package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import java.time.Duration;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicInteger;

/** A call stream a test writes the server frames of by hand. */
final class ScriptedConversation {
  private final Deque<StreamEvent<InvokeServerFrame>> ready = new ArrayDeque<>();
  private final Deque<CompletableFuture<StreamEvent<InvokeServerFrame>>> waiting =
      new ArrayDeque<>();
  private final AtomicInteger detaches = new AtomicInteger();
  private final AtomicInteger closes = new AtomicInteger();
  private final List<InvokeClientFrame> written = new ArrayList<>();
  private final boolean closesOnDetach;
  private StreamEvent.End<InvokeServerFrame> end;

  /** A stream the node closes when the caller detaches, or one that stays open. */
  ScriptedConversation(boolean closesOnDetach) {
    this.closesOnDetach = closesOnDetach;
  }

  static ScriptedConversation open() {
    return new ScriptedConversation(true);
  }

  Conversation conversation(Generation generation) {
    return new Conversation(
        this::next,
        () -> {
          detaches.incrementAndGet();
          if (closesOnDetach) {
            end(new RpcStatus(RpcCode.OK, "", true, false));
          }
        },
        closes::incrementAndGet,
        generation,
        this::write);
  }

  Conversation conversation() {
    return conversation(new Generation(1));
  }

  synchronized ScriptedConversation push(InvokeServerFrame... frames) {
    for (InvokeServerFrame frame : frames) {
      StreamEvent<InvokeServerFrame> event = new StreamEvent.Frame<>(frame);
      CompletableFuture<StreamEvent<InvokeServerFrame>> reader = waiting.poll();
      if (reader == null) {
        ready.add(event);
      } else {
        reader.complete(event);
      }
    }
    return this;
  }

  synchronized ScriptedConversation end(RpcStatus status) {
    end = new StreamEvent.End<>(status);
    CompletableFuture<StreamEvent<InvokeServerFrame>> reader = waiting.poll();
    while (reader != null) {
      reader.complete(end);
      reader = waiting.poll();
    }
    return this;
  }

  private synchronized void write(InvokeClientFrame frame) {
    written.add(frame);
    notifyAll();
  }

  /** What the caller wrote to the stream so far, in order. */
  synchronized List<InvokeClientFrame> written() {
    return List.copyOf(written);
  }

  /**
   * Returns once the caller wrote {@code count} frames; fails after the bound a test never meets.
   */
  synchronized List<InvokeClientFrame> awaitWritten(int count) {
    long deadline =
        System.nanoTime() + Duration.ofSeconds(Background.FAILURE_BOUND_SECONDS).toNanos();
    while (written.size() < count) {
      long remaining = deadline - System.nanoTime();
      if (remaining <= 0) {
        throw new AssertionError(
            "expected " + count + " frames written to the stream, saw " + written);
      }
      try {
        wait(remaining / 1_000_000, (int) (remaining % 1_000_000));
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted", interrupted);
      }
    }
    return List.copyOf(written);
  }

  int detaches() {
    return detaches.get();
  }

  int closes() {
    return closes.get();
  }

  private synchronized CompletableFuture<StreamEvent<InvokeServerFrame>> next() {
    CompletableFuture<StreamEvent<InvokeServerFrame>> next = new CompletableFuture<>();
    if (!ready.isEmpty()) {
      next.complete(ready.poll());
    } else if (end != null) {
      next.complete(end);
    } else {
      waiting.add(next);
    }
    return next;
  }
}
