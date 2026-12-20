package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CancellationException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import org.junit.jupiter.api.Test;

class PortTest {
  private final StopSignal stop = new StopSignal();
  private final AtomicInteger wakes = new AtomicInteger();

  private static ByteString bytes(String text) {
    return ByteString.copyFromUtf8(text);
  }

  private Port port(
      StreamKind kind, int credits, long creditBytes, long maxItemBytes, long maxItems) {
    return new Port(
        new StreamStart(kind, false, credits, creditBytes, maxItemBytes, maxItems),
        Optional.empty(),
        stop,
        wakes::incrementAndGet);
  }

  private Port channel() {
    return port(StreamKind.CHANNEL, 10, 1000, -1L, 0);
  }

  @Test
  void theCallersItemsAreReadInTheOrderTheyCameAndTheEndAfterTheLastOne() {
    Port port = port(StreamKind.STREAM_REQUEST, 0, 0, -1L, 0);
    port.item(1, bytes("a"));
    port.item(2, bytes("bb"));
    port.halfClose(3);
    assertEquals(Optional.of(bytes("a")), port.next());
    assertEquals(Optional.of(bytes("bb")), port.next());
    assertEquals(Optional.empty(), port.next());
    assertEquals(Optional.empty(), port.next());
  }

  @Test
  void theFirstItemOfTheInvocationIsItemOneAndTheNextTheCallerSendsIsItemTwo() {
    Port port =
        new Port(
            new StreamStart(StreamKind.STREAM_REQUEST, true, 0, 0, -1L, 0),
            Optional.of(bytes("first")),
            stop,
            wakes::incrementAndGet);
    port.item(2, bytes("second"));
    port.halfClose(3);
    assertEquals(Optional.of(bytes("first")), port.next());
    assertEquals(Optional.of(bytes("second")), port.next());
    assertEquals(Optional.empty(), port.next());
  }

  @Test
  void anItemOutOfOrderFailsTheReadOnceAfterTheItemsBeforeItAndTheStreamHasEndedAfterThat() {
    Port port = channel();
    port.item(1, bytes("a"));
    port.item(3, bytes("c"));
    port.item(2, bytes("b"));
    assertEquals(Optional.of(bytes("a")), port.next());
    IncomingException failed = assertThrows(IncomingException.class, port::next);
    assertEquals(IncomingException.Kind.OUT_OF_ORDER, failed.kind());
    assertEquals("the caller's item 3 came where item 2 was due", failed.getMessage());
    assertEquals(Optional.empty(), port.next());
  }

  @Test
  void anItemAfterTheHalfCloseAndAHalfCloseThatMovedAreViolations() {
    Port after = channel();
    after.item(1, bytes("a"));
    after.halfClose(2);
    after.item(2, bytes("b"));
    assertEquals(Optional.of(bytes("a")), after.next());
    assertEquals(
        IncomingException.Kind.AFTER_HALF_CLOSE,
        assertThrows(IncomingException.class, after::next).kind());

    Port moved = channel();
    moved.halfClose(1);
    moved.halfClose(1);
    assertEquals(Optional.empty(), moved.next());

    Port again = channel();
    again.halfClose(1);
    again.halfClose(2);
    assertEquals(
        IncomingException.Kind.AFTER_HALF_CLOSE,
        assertThrows(IncomingException.class, again::next).kind());

    Port early = channel();
    early.item(1, bytes("a"));
    early.halfClose(3);
    assertEquals(Optional.of(bytes("a")), early.next());
    IncomingException wrong = assertThrows(IncomingException.class, early::next);
    assertEquals("the caller's item 3 came where item 2 was due", wrong.getMessage());
  }

  @Test
  void aFrameThatCameAfterTheReadFailedOrEndedChangesNothing() {
    Port port = channel();
    port.item(5, bytes("x"));
    port.item(1, bytes("late"));
    port.halfClose(1);
    assertEquals(
        IncomingException.Kind.OUT_OF_ORDER,
        assertThrows(IncomingException.class, port::next).kind());
    port.item(1, bytes("later"));
    assertEquals(Optional.empty(), port.next());
  }

  @Test
  void aChannelThatHasNoUpOrNoDownIgnoresTheFramesOfTheOtherDirection() {
    Port watch = port(StreamKind.REQUEST_STREAM, 1, 10, -1L, 0);
    watch.item(1, bytes("a"));
    watch.halfClose(1);
    assertFalse(watch.hasOutbound());
    watch.close();
    assertEquals(Optional.empty(), watch.next());

    Port sync = port(StreamKind.STREAM_REQUEST, 0, 0, -1L, 0);
    sync.credits(5, 50);
    CompletableFuture<Boolean> sending =
        Background.run(() -> {
          try {
            sync.send(bytes("x"));
            return true;
          } catch (SendException refused) {
            return false;
          }
        });
    Background.awaitParked(sending);
    assertFalse(sending.isDone(), "credits of a call with no channel down are not counted");
    stop.stopWith(new Cancelled.Gone());
    assertFalse(Background.await(sending));
  }

  @Test
  void whatTheHandlerTakesIsGrantedBackAsOneFrameAfterItsItemsAndWakesTheResponder() {
    Port port = channel();
    port.item(1, bytes("aaa"));
    port.item(2, bytes("bb"));
    assertFalse(port.hasOutbound());
    assertEquals(Optional.of(bytes("aaa")), port.next());
    assertEquals(Optional.of(bytes("bb")), port.next());
    assertEquals(2, wakes.get());
    assertTrue(port.hasOutbound());
    port.send(bytes("out"));
    assertEquals(
        List.of(new Outbound.Item(1, bytes("out")), new Outbound.Credits(2, 5)),
        port.takeOutbound(10));
    assertFalse(port.hasOutbound());
    assertEquals(List.of(), port.takeOutbound(10));
  }

  @Test
  void onlyAsManyFramesAreTakenAsThereIsRoomForAndTheRestWait() {
    Port port = channel();
    port.send(bytes("1"));
    port.send(bytes("2"));
    port.send(bytes("3"));
    port.item(1, bytes("x"));
    port.next();
    assertEquals(List.of(), port.takeOutbound(0));
    assertEquals(
        List.of(new Outbound.Item(1, bytes("1")), new Outbound.Item(2, bytes("2"))),
        port.takeOutbound(2));
    assertEquals(
        List.of(new Outbound.Item(3, bytes("3")), new Outbound.Credits(1, 1)),
        port.takeOutbound(2));
    port.item(2, bytes("yy"));
    port.next();
    assertEquals(List.of(new Outbound.Credits(1, 2)), port.takeOutbound(1));
  }

  @Test
  void anItemSpendsOneItemAndItsBytesOfTheGrantAndIsNumberedFromOne() {
    Port port = port(StreamKind.REQUEST_STREAM, 2, 5, -1L, 0);
    port.send(bytes("abc"));
    port.send(bytes("de"));
    assertEquals(
        List.of(new Outbound.Item(1, bytes("abc")), new Outbound.Item(2, bytes("de"))),
        port.takeOutbound(10));
    assertEquals(2, wakes.get());
  }

  @Test
  void aSendWaitsForTheItemsAndForTheBytesItNeedsAndIsWrittenWhenACreditAddsThem() {
    Port port = port(StreamKind.REQUEST_STREAM, 0, 100, -1L, 0);
    CompletableFuture<String> noItems =
        Background.run(() -> {
          port.send(bytes("a"));
          return "sent";
        });
    Background.awaitParked(noItems);
    assertFalse(noItems.isDone());
    assertEquals(List.of(), port.takeOutbound(10));
    port.credits(1, 0);
    Background.awaitParked(noItems);
    assertFalse(noItems.isDone(), "an item is not covered by items alone: it needs its byte");
    port.credits(0, 1);
    assertEquals("sent", Background.await(noItems));
    assertEquals(List.of(new Outbound.Item(1, bytes("a"))), port.takeOutbound(10));
  }

  @Test
  void anItemLargerThanTheOpAllowsOrOverItsItemLimitIsRefusedBeforeItIsWritten() {
    Port port = port(StreamKind.REQUEST_STREAM, 10, 100, 3, 2);
    port.send(bytes("abc"));
    SendException large = assertThrows(SendException.class, () -> port.send(bytes("abcd")));
    assertEquals(SendException.Kind.ITEM_TOO_LARGE, large.kind());
    assertEquals("an item of 4 bytes is over the 3 the op allows", large.getMessage());
    port.send(bytes("x"));
    SendException many = assertThrows(SendException.class, () -> port.send(bytes("y")));
    assertEquals(SendException.Kind.TOO_MANY_ITEMS, many.kind());
    assertEquals("the op allows 2 items and all were sent", many.getMessage());
    assertEquals(2, port.takeOutbound(10).size());
  }

  @Test
  void theLimitsAreUnsignedSoAnItemIsNeverTooLargeForTheNoLimitOfAllOnes() {
    Port port = port(StreamKind.REQUEST_STREAM, 1, -1L, -1L, 0);
    port.send(ByteString.copyFrom(new byte[100]));
    assertEquals(1, port.takeOutbound(5).size());
  }

  @Test
  void aStoppedAttemptRefusesToSendAndSaysWhy() {
    Port port = channel();
    stop.stopWith(new Cancelled.Requested("no"));
    SendException stopped = assertThrows(SendException.class, () -> port.send(bytes("a")));
    assertEquals(SendException.Kind.STOPPED, stopped.kind());
    assertEquals(Optional.of(new Cancelled.Requested("no")), stopped.cancelled());
    assertFalse(port.hasOutbound());
  }

  @Test
  void aSendThatWaitsForCreditIsReleasedWhenTheAttemptIsStopped() {
    Port port = port(StreamKind.REQUEST_STREAM, 0, 0, -1L, 0);
    CompletableFuture<SendException> waiting =
        Background.run(() -> assertThrows(SendException.class, () -> port.send(bytes("a"))));
    Background.awaitParked(waiting);
    stop.stopWith(new Cancelled.DeadlinePassed());
    assertEquals(SendException.Kind.STOPPED, Background.await(waiting).kind());
  }

  @Test
  void aReadThatWaitsForAnItemIsReleasedByTheItemTheEndOrTheStop() {
    Port port = channel();
    CompletableFuture<Optional<ByteString>> item = Background.run(port::next);
    Background.awaitParked(item);
    port.item(1, bytes("a"));
    assertEquals(Optional.of(bytes("a")), Background.await(item));

    CompletableFuture<Optional<ByteString>> end = Background.run(port::next);
    Background.awaitParked(end);
    port.halfClose(2);
    assertEquals(Optional.empty(), Background.await(end));

    Port stoppable = channel();
    CompletableFuture<IncomingException> stopped =
        Background.run(() -> assertThrows(IncomingException.class, stoppable::next));
    Background.awaitParked(stopped);
    stop.stopWith(new Cancelled.SessionLost());
    IncomingException failed = Background.await(stopped);
    assertEquals(IncomingException.Kind.STOPPED, failed.kind());
    assertEquals(Optional.of(new Cancelled.SessionLost()), failed.cancelled());
    assertEquals(Optional.empty(), stoppable.next(), "a stopped read ends the stream");
  }

  @Test
  void aStopDropsTheItemsNotYetRead() {
    Port port = channel();
    port.item(1, bytes("a"));
    stop.stopWith(new Cancelled.Gone());
    assertThrows(IncomingException.class, port::next);
    assertEquals(Optional.empty(), port.next());
    assertFalse(port.hasOutbound(), "an item never read is never granted back");
  }

  @Test
  void aHandlerThatStopsReadingDropsWhatIsLeft() {
    Port port = channel();
    port.item(1, bytes("a"));
    port.close();
    assertEquals(Optional.empty(), port.next());
  }

  @Test
  void aThreadInterruptedWhileItWaitsKeepsItsInterruptAndStops() {
    Port reading = channel();
    Port sending = port(StreamKind.REQUEST_STREAM, 0, 0, -1L, 0);
    AtomicReference<Thread> reader = new AtomicReference<>();
    AtomicReference<Thread> sender = new AtomicReference<>();
    CompletableFuture<String> read =
        Background.run(() -> {
          reader.set(Thread.currentThread());
          try {
            reading.next();
            return "returned";
          } catch (CancellationException interrupted) {
            return Thread.currentThread().isInterrupted() ? interrupted.getMessage() : "lost";
          }
        });
    CompletableFuture<String> send =
        Background.run(() -> {
          sender.set(Thread.currentThread());
          try {
            sending.send(bytes("a"));
            return "returned";
          } catch (SendException interrupted) {
            return Thread.currentThread().isInterrupted()
                ? interrupted.kind() + ": " + interrupted.getMessage()
                : "lost";
          }
        });
    Background.awaitParked(read);
    Background.awaitParked(send);
    reader.get().interrupt();
    sender.get().interrupt();
    assertEquals(
        "the thread of the handler was interrupted while it waited for an item",
        Background.await(read));
    assertEquals(
        "INTERRUPTED: the thread was interrupted while it waited for the credit for an item of 1"
            + " bytes",
        Background.await(send));
  }
}
