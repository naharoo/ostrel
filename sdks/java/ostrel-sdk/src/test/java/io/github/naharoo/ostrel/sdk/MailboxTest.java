package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class MailboxTest {
  private static final RpcStatus ENDED = new RpcStatus(RpcCode.UNAVAILABLE, "x", false, false);

  private static Event.ShutdownRequested event() {
    return new Event.ShutdownRequested();
  }

  @Test
  void eventsAreTakenInTheOrderTheyWerePosted() {
    Mailbox mailbox = new Mailbox();
    Event first = new Event.Frame("a", new StreamEvent.End<>(ENDED));
    Event second = new Event.Frame("b", new StreamEvent.End<>(ENDED));
    mailbox.post(first);
    mailbox.post(second);
    assertEquals(first, mailbox.take());
    assertEquals(second, mailbox.take());
  }

  @Test
  void theMailboxCountsWhatWasPostedWhetherOrNotItWasTaken() {
    Mailbox mailbox = new Mailbox();
    assertEquals(0, mailbox.postedCount());
    mailbox.post(event());
    mailbox.post(event());
    mailbox.take();
    assertEquals(2, mailbox.postedCount());
  }

  @Test
  void aTakerThatFindsNothingWaitsForTheNextPost() {
    Mailbox mailbox = new Mailbox();
    CompletableFuture<Event> taken = Background.run(mailbox::take);
    mailbox.awaitIdle();
    assertFalse(taken.isDone());
    Event posted = event();
    mailbox.post(posted);
    assertEquals(posted, Background.await(taken));
  }

  @Test
  void theMailboxIsIdleOnlyOnceItsTakerIsWaitingWithNothingLeftToTake() {
    Mailbox mailbox = new Mailbox();
    assertFalse(mailbox.isIdle());
    CompletableFuture<Event> taken = Background.run(mailbox::take);
    mailbox.awaitIdle();
    assertTrue(mailbox.isIdle());
    mailbox.post(event());
    assertFalse(mailbox.isIdle());
    Background.await(taken);
    assertFalse(mailbox.isIdle());
  }

  @Test
  void aWaitForIdlenessEndsWhenTheTakerHasFinishedForGood() {
    Mailbox mailbox = new Mailbox();
    CompletableFuture<String> finished = new CompletableFuture<>();
    CompletableFuture<Void> waiter =
        Background.run(() -> {
          mailbox.awaitIdleOrFinished(finished);
          return null;
        });
    Background.awaitParked(waiter);
    assertFalse(waiter.isDone());
    finished.complete("done");
    Background.await(waiter);
  }

  @Test
  void aTakerThatIsInterruptedWhileItWaitsIsToldSo() {
    Mailbox mailbox = new Mailbox();
    CompletableFuture<Event> taken = Background.run(mailbox::take);
    mailbox.awaitIdle();
    mailbox.interruptTaker();
    org.junit.jupiter.api.Assertions.assertThrows(
        Mailbox.Interrupted.class,
        () -> {
          try {
            taken.get();
          } catch (java.util.concurrent.ExecutionException failed) {
            throw (RuntimeException) failed.getCause();
          }
        });
  }
}
