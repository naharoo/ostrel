package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import java.util.ArrayDeque;
import java.util.Deque;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicInteger;

/** A call stream a test writes the server frames of by hand. */
final class ScriptedConversation {
  private final Deque<StreamEvent<InvokeServerFrame>> ready = new ArrayDeque<>();
  private final Deque<CompletableFuture<StreamEvent<InvokeServerFrame>>> waiting =
      new ArrayDeque<>();
  private final AtomicInteger detaches = new AtomicInteger();
  private final AtomicInteger closes = new AtomicInteger();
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
        generation);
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
