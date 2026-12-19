package io.github.naharoo.ostrel.sdk;

import io.grpc.ClientCall;
import io.grpc.Metadata;
import io.grpc.Status;
import java.util.ArrayDeque;
import java.util.Deque;
import java.util.concurrent.CompletableFuture;

/**
 * The frames a stream carries to its reader, one asked for at a time so that a reader that stops
 * reading stops the peer, and the one end that follows them.
 */
final class Inbound<T> extends ClientCall.Listener<T> {
  private final StreamFacts facts;
  private final Runnable whenEnded;
  private final CompletableFuture<Void> opened = new CompletableFuture<>();
  private final Deque<StreamEvent<T>> buffered = new ArrayDeque<>();
  private final Deque<CompletableFuture<StreamEvent<T>>> waiting = new ArrayDeque<>();
  private ClientCall<?, T> call;
  private StreamEvent.End<T> end;

  Inbound(StreamFacts facts, Runnable whenEnded) {
    this.facts = facts;
    this.whenEnded = whenEnded;
  }

  void startedOn(ClientCall<?, T> call) {
    this.call = call;
  }

  /**
   * Completes when the peer answered the headers of the stream, or fails with how it ended first.
   */
  CompletableFuture<Void> opened() {
    return opened;
  }

  /** The next frame, or the end of the stream. */
  CompletableFuture<StreamEvent<T>> next() {
    CompletableFuture<StreamEvent<T>> next = new CompletableFuture<>();
    boolean ask = false;
    synchronized (this) {
      if (!buffered.isEmpty()) {
        next.complete(buffered.poll());
      } else if (end != null) {
        next.complete(end);
      } else {
        waiting.add(next);
        ask = true;
      }
    }
    if (ask) {
      call.request(1);
    }
    return next;
  }

  @Override
  public void onHeaders(Metadata headers) {
    opened.complete(null);
  }

  @Override
  public void onMessage(T message) {
    deliver(new StreamEvent.Frame<>(message));
  }

  @Override
  public void onClose(Status status, Metadata trailers) {
    RpcStatus ended = facts.statusOf(status);
    opened.completeExceptionally(new RpcStatusException(ended));
    StreamEvent.End<T> last = new StreamEvent.End<>(ended);
    CompletableFuture<StreamEvent<T>> reader;
    synchronized (this) {
      end = last;
      reader = waiting.poll();
    }
    whenEnded.run();
    while (reader != null) {
      reader.complete(last);
      synchronized (this) {
        reader = waiting.poll();
      }
    }
  }

  private void deliver(StreamEvent<T> event) {
    CompletableFuture<StreamEvent<T>> reader;
    synchronized (this) {
      reader = waiting.poll();
      if (reader == null) {
        buffered.add(event);
      }
    }
    if (reader != null) {
      reader.complete(event);
    }
  }
}
