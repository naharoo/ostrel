package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import java.time.Duration;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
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
  private CountDownLatch writesHeldUntil;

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
        this::closed,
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

  private void write(InvokeClientFrame frame) {
    CountDownLatch held;
    synchronized (this) {
      written.add(frame);
      notifyAll();
      held = writesHeldUntil;
    }
    if (held != null) {
      try {
        if (!held.await(Background.FAILURE_BOUND_SECONDS, TimeUnit.SECONDS)) {
          throw new AssertionError("a held write was never released");
        }
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted", interrupted);
      }
    }
  }

  /**
   * Makes every write block, after it is recorded, until the returned latch is counted down: a test
   * holds a write open to see what another thread does meanwhile.
   */
  synchronized CountDownLatch holdWrites() {
    writesHeldUntil = new CountDownLatch(1);
    return writesHeldUntil;
  }

  /**
   * Returns once every frame pushed was read and a reader waits for the next: whatever a reader
   * does with a frame it has done by then.
   */
  synchronized void awaitReaderWaiting() {
    long deadline =
        System.nanoTime() + Duration.ofSeconds(Background.FAILURE_BOUND_SECONDS).toNanos();
    while (!ready.isEmpty() || waiting.isEmpty()) {
      long remaining = deadline - System.nanoTime();
      if (remaining <= 0) {
        throw new AssertionError(
            "no reader waits for a frame: " + ready.size() + " frames are unread");
      }
      try {
        wait(remaining / 1_000_000, (int) (remaining % 1_000_000));
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted", interrupted);
      }
    }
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

  private synchronized void closed() {
    closes.incrementAndGet();
    notifyAll();
  }

  /**
   * Returns once the stream was closed {@code count} times, or fails naming what did not happen.
   */
  synchronized void awaitCloses(int count) {
    long deadline =
        System.nanoTime() + Duration.ofSeconds(Background.FAILURE_BOUND_SECONDS).toNanos();
    while (closes.get() < count) {
      long remaining = deadline - System.nanoTime();
      if (remaining <= 0) {
        throw new AssertionError("the stream was closed " + closes.get() + " times, not " + count);
      }
      try {
        wait(remaining / 1_000_000, (int) (remaining % 1_000_000));
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted", interrupted);
      }
    }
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
      notifyAll();
    }
    return next;
  }
}
