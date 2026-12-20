package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.StreamingFixture.at;
import static io.github.naharoo.ostrel.sdk.StreamingFixture.cancel;
import static io.github.naharoo.ostrel.sdk.StreamingFixture.credits;
import static io.github.naharoo.ostrel.sdk.StreamingFixture.halfClose;
import static io.github.naharoo.ostrel.sdk.StreamingFixture.item;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.StreamingCall.Pattern;
import io.github.naharoo.ostrel.sdk.wire.CallState;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import org.junit.jupiter.api.Test;

/**
 * A streaming call once it is open: the items it reads are granted back as they are taken, the
 * items it writes wait for credit and are numbered from one, and nothing about it is ever started
 * again.
 */
class StreamingCallTest {
  private static final String DROPPED = "the sender was dropped before it was closed";

  private final StreamingFixture fixture = new StreamingFixture();

  private static ByteString bytes(String text) {
    return ByteString.copyFromUtf8(text);
  }

  private static StreamingCall.Taken taken(StreamingCall call) {
    return Background.await(Background.run(call::next));
  }

  private static String text(StreamingCall.Taken taken) {
    return assertInstanceOf(StreamingCall.Taken.Item.class, taken).payload().toStringUtf8();
  }

  private static Failure failureOf(StreamingCall.Taken taken) {
    Completion completion = assertInstanceOf(StreamingCall.Taken.Failed.class, taken).completion();
    return assertInstanceOf(Completion.Failed.class, completion).failure();
  }

  private static CompletableFuture<Void> sending(StreamingCall call, String item) {
    return Background.run(() -> {
      call.send(bytes(item));
      return null;
    });
  }

  private static SendException sendFailure(StreamingCall call, String item) {
    return assertThrows(SendException.class, () -> call.send(bytes(item)));
  }

  /**
   * The node grants {@code items} and {@code bytes}, and the call is read to have counted them
   * before anything waits on them: a grant that never reached the call fails here, naming it, where
   * a sender waiting for it would wait out its bound.
   */
  private static void grant(
      ScriptedConversation script, StreamingCall call, int items, long bytes) {
    StreamingCall.Granted before = call.granted();
    script.push(Frames.credits(items, bytes));
    script.awaitReaderWaiting();
    StreamingCall.Granted after = call.granted();
    assertEquals(
        before.items() + items,
        after.items(),
        "the credit of " + items + " items the node granted never reached the call");
    assertEquals(
        before.bytes() + bytes,
        after.bytes(),
        "the credit of " + bytes + " bytes the node granted never reached the call");
  }

  @Test
  void aGrantIsCountedOnTopOfTheOneAcceptedNamedAsSoonAsItIsRead() {
    ScriptedConversation script = StreamingFixture.accepting(1, 10);
    StreamingCall call = stream(Pattern.CHANNEL, script);
    assertEquals(new StreamingCall.Granted(1, 10), call.granted());

    grant(script, call, 2, 5);

    assertEquals(new StreamingCall.Granted(3, 15), call.granted());
  }

  private StreamingCall stream(Pattern pattern, ScriptedConversation script) {
    return fixture.open(pattern, script, StreamingFixture.opening());
  }

  // ------------------------------------------------------------------ the items it reads

  @Test
  void theItemsOfARequestStreamComeInOrderAndTheCallEndsCleanlyWhenItEndsOkWithNoPayload() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0)
            .push(Frames.item(1, "a"), Frames.item(2, "bb"), Frames.ok(""));
    StreamingCall call =
        fixture.open(Pattern.REQUEST_STREAM, script, StreamingFixture.withItem("go"));

    assertEquals("a", text(taken(call)));
    assertEquals("bb", text(taken(call)));
    assertInstanceOf(StreamingCall.Taken.End.class, taken(call));
    assertInstanceOf(StreamingCall.Taken.End.class, taken(call));
  }

  @Test
  void anItemIsGrantedBackWithItsBytesWhenTheConsumerTakesItAndNotBefore() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0).push(Frames.item(1, "a"), Frames.item(2, "bb"));
    StreamingCall call =
        fixture.open(Pattern.REQUEST_STREAM, script, StreamingFixture.withItem("go"));
    script.awaitReaderWaiting();
    assertEquals(List.of(), script.written());

    assertEquals("a", text(taken(call)));
    assertEquals(List.of(credits(1, 1)), script.written());

    assertEquals("bb", text(taken(call)));
    assertEquals(List.of(credits(1, 1), credits(1, 2)), script.written());
  }

  @Test
  void aDeclaredErrorEndsTheItemsOnceAndTheyStayEnded() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0).push(Frames.appError("acme.Oops", "why"));
    StreamingCall call =
        fixture.open(Pattern.REQUEST_STREAM, script, StreamingFixture.withItem("go"));

    StreamingCall.Taken ended = taken(call);

    Completion.Declared declared =
        assertInstanceOf(
            Completion.Declared.class,
            assertInstanceOf(StreamingCall.Taken.Failed.class, ended).completion());
    assertEquals("acme.Oops", declared.error().typeName());
    assertInstanceOf(StreamingCall.Taken.End.class, taken(call));
  }

  @Test
  void anyOtherOutcomeEndsTheItemsWithTheFailureTheNodeDecided() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0)
            .push(
                Frames.item(1, "a"),
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.RESPONDER_FAILED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.YES));
    StreamingCall call =
        fixture.open(Pattern.REQUEST_STREAM, script, StreamingFixture.withItem("go"));

    assertEquals("a", text(taken(call)));
    Failure failure = failureOf(taken(call));

    assertEquals(OutcomeCode.RESPONDER_FAILED, failure.code());
    assertEquals(Executed.YES, failure.executed());
    assertEquals(Optional.empty(), failure.interruption());
    assertInstanceOf(StreamingCall.Taken.End.class, taken(call));
  }

  @Test
  void anOkEndThatCarriesAPayloadOnACallThatAnswersInItemsBreaksTheProtocol() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0).push(Frames.ok("extra"));
    StreamingCall call =
        fixture.open(Pattern.REQUEST_STREAM, script, StreamingFixture.withItem("go"));

    Failure failure = failureOf(taken(call));

    assertEquals(
        Optional.of(new Interruption.Protocol(ProtocolViolation.payloadOnAStreamEnd())),
        failure.interruption());
    assertEquals(OutcomeCode.INTERNAL, failure.code());
  }

  @Test
  void aStreamThatBreaksEndsInterruptedOnceAndIsNeverStartedAgainOrAttachedTo() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0).push(Frames.item(1, "a"));
    StreamingCall call =
        fixture.open(Pattern.REQUEST_STREAM, script, StreamingFixture.withItem("go"));
    assertEquals("a", text(taken(call)));

    script.end(new RpcStatus(RpcCode.UNAVAILABLE, "draining", true, false));
    Failure failure = failureOf(taken(call));

    assertEquals(OutcomeCode.STREAM_INTERRUPTED, failure.code());
    assertEquals(Executed.UNKNOWN, failure.executed());
    assertEquals(
        Optional.of(
            new Interruption.StreamLost(new StreamBroken.Rpc(RpcCode.UNAVAILABLE, "draining"))),
        failure.interruption());
    assertInstanceOf(StreamingCall.Taken.End.class, taken(call));
    fixture.clock.advance(Duration.ofHours(1));
    assertEquals(List.of(), fixture.clock.pending(RunningCall.REATTACH_BACKOFF));
    assertEquals(1, fixture.rpcs.streamings().size());
    assertEquals(List.of(), fixture.rpcs.attaches());
    assertEquals(List.of(), fixture.rpcs.invokes());
  }

  @Test
  void aStreamThatFallsSilentEndsInterruptedAfterThreeMissedKeepalivesAndNamesWhatDidNotArrive() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0);
    StreamingCall call =
        fixture.open(Pattern.REQUEST_STREAM, script, StreamingFixture.withItem("go"));
    CompletableFuture<StreamingCall.Taken> reading = Background.run(call::next);
    fixture.clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(90));

    fixture.clock.advance(Duration.ofSeconds(89));
    assertFalse(reading.isDone());
    fixture.clock.advance(Duration.ofSeconds(1));

    Failure failure = failureOf(Background.await(reading));
    assertEquals(
        Optional.of(new Interruption.StreamLost(new StreamBroken.Silent(Duration.ofSeconds(90)))),
        failure.interruption());
    assertEquals(
        "the call's stream broke, and a streaming call is never recovered: the call's stream"
            + " carried no frame for 90s, so the gateway serving it is gone",
        failure.detail());
    assertEquals(1, script.closes());
  }

  @Test
  void aFrameACallOfItsPatternIsNeverSentBreaksTheProtocolNamingIt() {
    ScriptedConversation credits = StreamingFixture.accepting(0, 0).push(Frames.credits(1, 1));
    ScriptedConversation progress = StreamingFixture.accepting(0, 0).push(Frames.progress(1, "p"));
    ScriptedConversation again = StreamingFixture.accepting(0, 0).push(Frames.accepted());
    ScriptedConversation items = StreamingFixture.accepting(1, 1).push(Frames.item(1, "a"));

    assertEquals(
        Optional.of(
            new Interruption.Protocol(
                ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.CREDITS))),
        failureOf(taken(stream(Pattern.REQUEST_STREAM, credits))).interruption());
    assertEquals(
        Optional.of(
            new Interruption.Protocol(
                ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.PROGRESS))),
        failureOf(taken(stream(Pattern.REQUEST_STREAM, progress))).interruption());
    assertEquals(
        Optional.of(new Interruption.Protocol(ProtocolViolation.acceptedTwice())),
        failureOf(taken(stream(Pattern.REQUEST_STREAM, again))).interruption());
    StreamingCall upload = stream(Pattern.STREAM_REQUEST, items);
    Failure unexpected =
        assertInstanceOf(
                Completion.Failed.class, Background.await(Background.run(upload::response)))
            .failure();
    assertEquals(
        Optional.of(
            new Interruption.Protocol(
                ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.ITEM))),
        unexpected.interruption());
  }

  @Test
  void aCancelAsksOstrelToStopTheCallWithTheReasonAndAnswersWhereItStands() throws Exception {
    StreamingCall call = stream(Pattern.REQUEST_STREAM, StreamingFixture.accepting(0, 0));
    fixture.rpcs.willCancel(
        ScriptedRpcs.answered(
            CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp(StreamingFixture.OP)
                .setState(CallState.RUNNING)
                .setCancelRequested(true)
                .build(),
            1));

    CallSnapshot snapshot = call.cancel("stop");

    assertTrue(snapshot.cancelRequested());
    assertEquals(1, fixture.rpcs.cancels().size());
    assertEquals(Frames.CALL, fixture.rpcs.cancels().get(0).getCallId());
    assertEquals("stop", fixture.rpcs.cancels().get(0).getReason());
  }

  @Test
  void aCancelReasonOverTheLimitIsRefusedBeforeAnythingIsSent() {
    StreamingCall call = stream(Pattern.REQUEST_STREAM, StreamingFixture.accepting(0, 0));

    IllegalArgumentException refused =
        assertThrows(IllegalArgumentException.class, () -> call.cancel("x".repeat(257)));

    assertEquals("a cancel reason has 257 characters, more than 256", refused.getMessage());
    assertEquals(List.of(), fixture.rpcs.cancels());
  }

  @Test
  void aCallThatEndedClosesItsStreamOnce() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0).push(Frames.ok("done"));
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    Background.await(Background.run(call::response));

    script.awaitCloses(1);

    assertEquals(1, script.closes());
  }

  @Test
  void stoppingToReadClosesTheStreamAndWritesNoDetachNorCancel() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0);
    StreamingCall call = stream(Pattern.REQUEST_STREAM, script);

    call.close();

    assertEquals(1, script.closes());
    assertEquals(0, script.detaches());
    assertEquals(List.of(), script.written());
  }

  // ------------------------------------------------------------------ the items it writes

  @Test
  void itemsAreNumberedFromOneAndWrittenWhileTheGrantCoversThemAndTheNextWaitsForCredit() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    call.send(bytes("a"));
    call.send(bytes("b"));
    CompletableFuture<Void> third = sending(call, "c");
    Background.awaitParked(third);

    assertEquals(List.of(item(1, "a"), item(2, "b")), script.written());
    grant(script, call, 1, 10);
    Background.await(third);
    assertEquals(List.of(item(1, "a"), item(2, "b"), item(3, "c")), script.written());
  }

  @Test
  void theFirstItemOfTheHeaderIsItemOneAndSpendsTheGrantOfOneItemAndItsBytes() {
    ScriptedConversation script = StreamingFixture.accepting(2, 4);
    StreamingCall call = fixture.open(Pattern.CHANNEL, script, StreamingFixture.withItem("abc"));

    call.send(bytes("d"));
    CompletableFuture<Void> third = sending(call, "e");
    Background.awaitParked(third);

    assertEquals(List.of(item(2, "d")), script.written());
    grant(script, call, 1, 1);
    Background.await(third);
    assertEquals(List.of(item(2, "d"), item(3, "e")), script.written());
  }

  @Test
  void anItemWaitsForTheBytesItNeedsWhateverTheItemsLeft() {
    ScriptedConversation script = StreamingFixture.accepting(5, 5);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    call.send(bytes("aaa"));
    CompletableFuture<Void> second = sending(call, "bbb");
    Background.awaitParked(second);
    assertEquals(List.of(item(1, "aaa")), script.written());

    grant(script, call, 0, 1);
    Background.await(second);
    assertEquals(List.of(item(1, "aaa"), item(2, "bbb")), script.written());
  }

  @Test
  void anItemWaitsForTheItemsItNeedsWhateverTheBytesLeft() {
    ScriptedConversation script = StreamingFixture.accepting(1, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    call.send(bytes("a"));
    CompletableFuture<Void> second = sending(call, "b");
    Background.awaitParked(second);
    assertEquals(List.of(item(1, "a")), script.written());

    grant(script, call, 1, 0);
    Background.await(second);
    assertEquals(List.of(item(1, "a"), item(2, "b")), script.written());
  }

  @Test
  void anItemLargerThanTheWindowIsRefusedAndTakesNeitherCreditNorANumber() {
    ScriptedConversation script = StreamingFixture.accepting(1, 5);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    SendException refused = sendFailure(call, "abcdef");

    assertEquals(SendException.Kind.LARGER_THAN_THE_WINDOW, refused.kind());
    assertEquals(
        "an item of 6 bytes is larger than the window of 5 bytes, so no grant can cover it",
        refused.getMessage());
    call.send(bytes("abcde"));
    assertEquals(List.of(item(1, "abcde")), script.written());
  }

  @Test
  void aWindowOfMoreThanHalfTheUnsignedRangeIsReadAsTheLargeNumberItIs() {
    ScriptedConversation script = StreamingFixture.accepting(1, -1L);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    call.send(bytes("abc"));

    assertEquals(List.of(item(1, "abc")), script.written());
  }

  @Test
  void anItemExactlyTheWindowIsNotLargerThanIt() {
    ScriptedConversation script = StreamingFixture.accepting(1, 5);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    call.send(bytes("abcde"));

    assertEquals(List.of(item(1, "abcde")), script.written());
  }

  @Test
  void aCallThatNamedNoWindowRefusesNoItemForItsSizeAndWaitsForCreditInstead() {
    ScriptedConversation script = StreamingFixture.accepting(1, 0);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    CompletableFuture<Void> sending = sending(call, "abc");
    Background.awaitParked(sending);

    assertEquals(List.of(), script.written());
    grant(script, call, 0, 3);
    Background.await(sending);
    assertEquals(List.of(item(1, "abc")), script.written());
  }

  @Test
  void aHalfCloseIsNumberedOnePastTheLastItemAndNeedsNoCredit() {
    ScriptedConversation script = StreamingFixture.accepting(1, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    call.send(bytes("a"));

    call.halfClose();

    assertEquals(List.of(item(1, "a"), halfClose(2)), script.written());
  }

  @Test
  void aSenderThatSentNothingHalfClosesAtOne() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    call.halfClose();

    assertEquals(List.of(halfClose(1)), script.written());
  }

  @Test
  void theHalfCloseCountsTheFirstItemOfTheHeader() {
    ScriptedConversation script = StreamingFixture.accepting(1, 100);
    StreamingCall call = fixture.open(Pattern.CHANNEL, script, StreamingFixture.withItem("a"));

    call.halfClose();

    assertEquals(List.of(halfClose(2)), script.written());
  }

  @Test
  void aClosedSenderRefusesMoreItemsAndAnotherHalfCloseAndWritesNothing() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    call.halfClose();

    SendException item = sendFailure(call, "a");
    SendException again = assertThrows(SendException.class, call::halfClose);

    assertEquals(SendException.Kind.SENDER_CLOSED, item.kind());
    assertEquals(SendException.Kind.SENDER_CLOSED, again.kind());
    assertEquals("the sender was closed", item.getMessage());
    assertEquals(List.of(halfClose(1)), script.written());
  }

  @Test
  void aSenderAbandonedBeforeItWasClosedCancelsTheCallOnceAndRefusesMoreItems() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    call.send(bytes("a"));

    call.abandon();
    call.abandon();

    assertEquals(List.of(item(1, "a"), cancel(DROPPED)), script.written());
    assertEquals(SendException.Kind.SENDER_CLOSED, sendFailure(call, "b").kind());
  }

  @Test
  void aSenderThatWasClosedCancelsNothingWhenItIsAbandoned() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    call.halfClose();

    call.abandon();

    assertEquals(List.of(halfClose(1)), script.written());
  }

  @Test
  void aSenderAbandonedAfterTheCallEndedCancelsNothing() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100).push(Frames.ok("done"));
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    Background.await(Background.run(call::response));

    call.abandon();

    assertEquals(List.of(), script.written());
  }

  @Test
  void anItemSentAfterTheCallEndedFailsAndNamesTheCreditThatCannotArrive() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100).push(Frames.ok("done"));
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    Background.await(Background.run(call::response));

    SendException refused = sendFailure(call, "abc");

    assertEquals(SendException.Kind.CALL_ENDED, refused.kind());
    assertEquals(
        "the call ended before the credit for an item of 3 bytes arrived", refused.getMessage());
    assertEquals(List.of(), script.written());
  }

  @Test
  void aHalfCloseAfterTheCallEndedFails() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100).push(Frames.ok("done"));
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    Background.await(Background.run(call::response));

    SendException refused = assertThrows(SendException.class, call::halfClose);

    assertEquals(SendException.Kind.CALL_ENDED, refused.kind());
    assertEquals("the call ended, so the sender cannot be closed", refused.getMessage());
    assertEquals(List.of(), script.written());
  }

  @Test
  void aSendThatWaitsIsWokenByTheEndOfTheCall() {
    ScriptedConversation script = StreamingFixture.accepting(1, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    call.send(bytes("a"));
    CompletableFuture<Void> waiting = sending(call, "b");
    Background.awaitParked(waiting);

    script.push(Frames.ok("done"));

    SendException refused = assertThrows(SendException.class, () -> Background.await(waiting));
    assertEquals(SendException.Kind.CALL_ENDED, refused.kind());
  }

  @Test
  void aSendWaitingForCreditThatNeverComesFailsWhenTheStreamHasBeenSilentForThreeKeepalives() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    CompletableFuture<Void> waiting = sending(call, "b");
    Background.awaitParked(waiting);
    fixture.clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(90));

    fixture.clock.advance(Duration.ofSeconds(90));

    SendException refused = assertThrows(SendException.class, () -> Background.await(waiting));
    assertEquals(SendException.Kind.CALL_ENDED, refused.kind());
    assertEquals(
        "the call ended before the credit for an item of 1 bytes arrived", refused.getMessage());
    assertEquals(List.of(), script.written());
  }

  @Test
  void aSendWaitingForCreditIsInterruptedWithoutLosingTheInterruptOrWritingAnything() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    java.util.concurrent.atomic.AtomicReference<Throwable> failed =
        new java.util.concurrent.atomic.AtomicReference<>();
    java.util.concurrent.atomic.AtomicBoolean flagged =
        new java.util.concurrent.atomic.AtomicBoolean();
    Thread sender =
        new Thread(() -> {
          try {
            call.send(bytes("a"));
          } catch (SendException interrupted) {
            failed.set(interrupted);
            flagged.set(Thread.currentThread().isInterrupted());
          }
        });
    sender.setDaemon(true);
    sender.start();
    long deadline =
        System.nanoTime() + Duration.ofSeconds(Background.FAILURE_BOUND_SECONDS).toNanos();
    while (sender.getState() != Thread.State.WAITING) {
      if (!sender.isAlive() || System.nanoTime() > deadline) {
        throw new AssertionError("the sender did not wait for credit: it is " + sender.getState());
      }
      Thread.onSpinWait();
    }

    sender.interrupt();
    try {
      sender.join(Background.FAILURE_BOUND_SECONDS * 1000);
    } catch (InterruptedException interrupted) {
      throw new AssertionError(interrupted);
    }

    SendException refused = assertInstanceOf(SendException.class, failed.get());
    assertEquals(SendException.Kind.INTERRUPTED, refused.kind());
    assertTrue(flagged.get());
    assertEquals(List.of(), script.written());
  }

  @Test
  void theResponseOfAStreamRequestIsWhatTheCallEndedWith() {
    ScriptedConversation script = StreamingFixture.accepting(1, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    CompletableFuture<Completion> waiting = Background.run(call::response);
    Background.awaitParked(waiting);

    script.push(Frames.ok("abc"));

    Completion.Response response =
        assertInstanceOf(Completion.Response.class, Background.await(waiting));
    assertEquals("abc", new String(response.payload(), java.nio.charset.StandardCharsets.UTF_8));
  }

  @Test
  void aStreamRequestWhoseStreamBreaksEndsInterruptedAndIsNeverStartedAgain() {
    ScriptedConversation script = StreamingFixture.accepting(1, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);

    script.end(new RpcStatus(RpcCode.OK, "", true, false));

    Failure failure =
        assertInstanceOf(Completion.Failed.class, Background.await(Background.run(call::response)))
            .failure();
    assertEquals(OutcomeCode.STREAM_INTERRUPTED, failure.code());
    assertEquals(
        Optional.of(new Interruption.StreamLost(new StreamBroken.Closed())),
        failure.interruption());
    assertEquals(1, fixture.rpcs.streamings().size());
  }

  @Test
  void aChannelReadsWhileItWritesAndClosingItsSenderDoesNotEndWhatItReads() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    StreamingCall call = stream(Pattern.CHANNEL, script);

    call.send(bytes("x"));
    script.push(Frames.item(1, "why"));
    assertEquals("why", text(taken(call)));
    call.halfClose();
    script.push(Frames.item(2, "more"));
    assertEquals("more", text(taken(call)));

    assertEquals(
        List.of(item(1, "x"), credits(1, 3), halfClose(2), credits(1, 4)), script.written());
  }

  @Test
  void twoSendersNeverInterleaveTheNumberingOfAnItemWithTheWriteOfAnother() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    CountDownLatch release = script.holdWrites();

    CompletableFuture<Void> first = sending(call, "a");
    script.awaitWritten(1);
    CompletableFuture<Void> second = sending(call, "b");
    Background.awaitParked(second);

    assertEquals(List.of(item(1, "a")), script.written());
    release.countDown();
    Background.await(first);
    Background.await(second);
    assertEquals(List.of(item(1, "a"), item(2, "b")), script.written());
  }

  @Test
  void aGrantThatArrivesBeforeAnySenderWaitsIsKeptForTheNextOne() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0);
    StreamingCall call = stream(Pattern.STREAM_REQUEST, script);
    grant(script, call, 1, 1);
    script.awaitReaderWaiting();

    call.send(bytes("a"));

    assertEquals(List.of(item(1, "a")), script.written());
  }
}
