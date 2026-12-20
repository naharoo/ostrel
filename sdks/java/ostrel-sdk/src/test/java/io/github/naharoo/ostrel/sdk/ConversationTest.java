package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.Test;

/** A stream of a call, which is dropped once however often the caller drops it. */
class ConversationTest {
  @Test
  void aStreamDroppedTwiceIsDroppedOnce() {
    AtomicInteger drops = new AtomicInteger();
    Conversation conversation =
        new Conversation(
            CompletableFuture::new, () -> {}, drops::incrementAndGet, new Generation(1));

    conversation.close();
    conversation.close();

    assertEquals(1, drops.get());
  }
}
