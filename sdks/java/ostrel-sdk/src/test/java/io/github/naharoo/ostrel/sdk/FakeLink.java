package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.List;
import java.util.concurrent.CompletableFuture;

/** The two ends of a Session a test writes the node's side of. */
final class FakeLink implements SessionLink {
  private final Deque<StreamEvent<SessionServerFrame>> scripted = new ArrayDeque<>();
  private final List<SessionClientFrame> sent = new ArrayList<>();
  private CompletableFuture<StreamEvent<SessionServerFrame>> waiting;
  private StreamEvent<SessionServerFrame> ended;
  private boolean halfClosed;
  private boolean cancelled;

  /** The node sends a frame. */
  void serverSends(SessionServerFrame frame) {
    deliver(new StreamEvent.Frame<>(frame));
  }

  /** The node ends the Session with a status. */
  void serverEnds(RpcStatus status) {
    deliver(new StreamEvent.End<>(status));
  }

  private void deliver(StreamEvent<SessionServerFrame> event) {
    CompletableFuture<StreamEvent<SessionServerFrame>> reader;
    synchronized (this) {
      reader = waiting;
      waiting = null;
      if (reader == null) {
        scripted.add(event);
      }
    }
    if (reader != null) {
      reader.complete(event);
    }
  }

  @Override
  public synchronized CompletableFuture<StreamEvent<SessionServerFrame>> next() {
    StreamEvent<SessionServerFrame> next = scripted.poll();
    if (next == null) {
      next = ended;
    }
    if (next instanceof StreamEvent.End<SessionServerFrame>) {
      ended = next;
    }
    if (next != null) {
      return CompletableFuture.completedFuture(next);
    }
    waiting = new CompletableFuture<>();
    return waiting;
  }

  @Override
  public synchronized void send(SessionClientFrame frame) {
    sent.add(frame);
    notifyAll();
  }

  @Override
  public synchronized void halfClose() {
    halfClosed = true;
  }

  @Override
  public synchronized void cancel() {
    cancelled = true;
    notifyAll();
  }

  /** Returns once {@code count} frames were written; fails after real time a test never reaches. */
  synchronized void awaitSent(int count) {
    awaitUntil(
        () -> sent.size() >= count,
        () -> "expected " + count + " frames written, saw " + sent.size());
  }

  synchronized void awaitCancelled() {
    awaitUntil(() -> cancelled, () -> "the link was never cancelled");
  }

  private void awaitUntil(
      java.util.function.BooleanSupplier done, java.util.function.Supplier<String> failure) {
    long deadline = System.nanoTime() + patience().toNanos();
    while (!done.getAsBoolean()) {
      long remaining = deadline - System.nanoTime();
      if (remaining <= 0) {
        throw new AssertionError(failure.get());
      }
      try {
        wait(remaining / 1_000_000, (int) (remaining % 1_000_000));
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted", interrupted);
      }
    }
  }

  synchronized List<SessionClientFrame> sent() {
    return List.copyOf(sent);
  }

  synchronized boolean halfClosed() {
    return halfClosed;
  }

  synchronized boolean cancelled() {
    return cancelled;
  }

  static Duration patience() {
    return Duration.ofSeconds(Background.FAILURE_BOUND_SECONDS);
  }
}
