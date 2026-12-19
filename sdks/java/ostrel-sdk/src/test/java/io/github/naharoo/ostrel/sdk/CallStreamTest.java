package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.Accepted;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

/**
 * How a caller reads one call stream: the frames it acts on and the silence it counts as broken.
 */
class CallStreamTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final Duration DEFAULT_SILENCE = Duration.ofSeconds(90);

  private final ManualTime clock = ManualTime.startingAt(WALL);
  private final ScriptedConversation script = ScriptedConversation.open();
  private final CallStream stream = new CallStream(script.conversation(), clock.time());

  private static Moment at(long seconds) {
    return Moment.afterStart(Duration.ofSeconds(seconds));
  }

  private static RpcStatus gatewayStatus(RpcCode code, String message) {
    return new RpcStatus(code, message, true, false);
  }

  @Test
  void anAcceptedFrameIsTheCallItNamesWithTheDeadlineAndTheKeepaliveDefault() {
    script.push(Frames.accepted());

    Read.Accepted read = assertInstanceOf(Read.Accepted.class, stream.read());

    assertEquals(CallId.parse(Frames.CALL), read.call().callId());
    assertEquals(Frames.DEADLINE, read.call().deadline());
    assertFalse(read.call().attached());
    assertFalse(read.call().deprecated());
    assertEquals(Duration.ofSeconds(30), read.call().keepaliveInterval());
  }

  @Test
  void aKeepaliveIntervalANodeNamesIsKeptBetweenTheShortestAndTheLongestOneBelieved() {
    for (long[] named : new long[][] {{10, 10}, {0, 30}, {1, 1}, {3600, 3600}}) {
      ScriptedConversation scripted = ScriptedConversation.open();
      scripted.push(
          Frames.accepted(
              Frames.acceptedBody()
                  .setKeepaliveInterval(Frames.duration(Duration.ofSeconds(named[0])))));
      Read.Accepted read =
          assertInstanceOf(
              Read.Accepted.class, new CallStream(scripted.conversation(), clock.time()).read());
      assertEquals(Duration.ofSeconds(named[1]), read.call().keepaliveInterval(), "" + named[0]);
    }
    for (Duration named :
        List.of(Duration.ofMillis(999), Duration.ofSeconds(3601), Duration.ofDays(2))) {
      ScriptedConversation scripted = ScriptedConversation.open();
      scripted.push(
          Frames.accepted(Frames.acceptedBody().setKeepaliveInterval(Frames.duration(named))));
      Read.Accepted read =
          assertInstanceOf(
              Read.Accepted.class, new CallStream(scripted.conversation(), clock.time()).read());
      Duration expected =
          named.compareTo(Duration.ofSeconds(1)) < 0
              ? Duration.ofSeconds(1)
              : Duration.ofSeconds(3600);
      assertEquals(expected, read.call().keepaliveInterval(), "" + named);
    }
  }

  @Test
  void anAcceptedFrameThatNamesNoCallIdOrNoDeadlineOrAnImpossibleOneIsABrokenProtocol() {
    script.push(Frames.accepted(Frames.acceptedBody().setCallId("nope")));
    assertEquals(new Read.Violated(ProtocolViolation.acceptedNotACallId("nope")), stream.read());

    ScriptedConversation noDeadline = ScriptedConversation.open();
    noDeadline.push(Frames.accepted(Accepted.newBuilder().setCallId(Frames.CALL)));
    assertEquals(
        new Read.Violated(ProtocolViolation.acceptedWithoutDeadline()),
        new CallStream(noDeadline.conversation(), clock.time()).read());

    ScriptedConversation impossible = ScriptedConversation.open();
    impossible.push(
        Frames.accepted(
            Frames.acceptedBody()
                .setDeadline(
                    com.google.protobuf.Timestamp.newBuilder().setSeconds(Long.MAX_VALUE))));
    assertEquals(
        new Read.Violated(ProtocolViolation.acceptedDeadlineNotATime()),
        new CallStream(impossible.conversation(), clock.time()).read());
  }

  @Test
  void aProgressFrameIsAReportAndOneAboveAHundredPercentIsABrokenProtocol() {
    script.push(Frames.progress(40, "packing"), Frames.progress(101, "too far"));

    Read.Progress read = assertInstanceOf(Read.Progress.class, stream.read());

    assertEquals(Optional.of(40), read.report().percent());
    assertEquals("packing", read.report().message());
    assertEquals(new Read.Violated(ProtocolViolation.progressOutOfRange(101)), stream.read());
  }

  @Test
  void aProgressFrameWithNoPercentReportsNone() {
    script.push(Frames.progressWithoutPercent("working"));

    Read.Progress read = assertInstanceOf(Read.Progress.class, stream.read());

    assertEquals(Optional.empty(), read.report().percent());
  }

  @Test
  void aFinalFrameCompletesTheCall() {
    script.push(Frames.ok("the response"));

    Read.Completed read = assertInstanceOf(Read.Completed.class, stream.read());

    assertInstanceOf(Completion.Response.class, read.completion());
  }

  @Test
  void keepalivesAreReadAndDroppedSoTheNextFrameIsTheOneActedOn() {
    script.push(Frames.keepalive(), Frames.keepalive(), Frames.progress(1, "x"));

    assertInstanceOf(Read.Progress.class, stream.read());
  }

  @Test
  void aMovedFrameIsAStreamThatBrokeBecauseTheNodeSendsTheCallElsewhere() {
    script.push(Frames.moved("rolling"));

    assertEquals(new Read.Broken(new StreamBroken.Moved("rolling")), stream.read());
  }

  @Test
  void aFrameThatNoCallOfThisKindIsSentIsABrokenProtocolNamingIt() {
    script.push(Frames.item(), Frames.credits(), Frames.empty());

    assertEquals(
        new Read.Violated(ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.ITEM)),
        stream.read());
    assertEquals(
        new Read.Violated(ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.CREDITS)),
        stream.read());
    assertEquals(new Read.Violated(ProtocolViolation.emptyFrame()), stream.read());
  }

  @Test
  void aBranchFrameIsReadAsTheBranchItIsAndLeftToTheCallThatFollowsBranches() {
    script.push(Frames.branch("east", "e"));

    Read.Branch branch = assertInstanceOf(Read.Branch.class, stream.read());

    assertEquals(Frames.wireBranch("east", "e"), branch.frame());
  }

  @Test
  void aFinalFrameThatListsBranchesIsReadAsTheDecisionWithThem() {
    script.push(
        Frames.decided("all", Frames.wireBranch("east", "e"), Frames.wireBranch("west", "w")),
        Frames.ok("alone"));

    Read.Decided decided = assertInstanceOf(Read.Decided.class, stream.read());
    Read.Completed alone = assertInstanceOf(Read.Completed.class, stream.read());

    assertEquals(
        List.of(Frames.wireBranch("east", "e"), Frames.wireBranch("west", "w")), decided.listed());
    assertEquals(
        "all",
        new String(
            ((Completion.Response) decided.completion()).payload(),
            java.nio.charset.StandardCharsets.UTF_8));
    assertEquals(
        "alone",
        new String(
            ((Completion.Response) alone.completion()).payload(),
            java.nio.charset.StandardCharsets.UTF_8));
  }

  @Test
  void aStreamTheGatewayEndedWithAStatusIsBrokenByThatStatus() {
    script.end(gatewayStatus(RpcCode.UNAVAILABLE, "draining"));

    assertEquals(
        new Read.Broken(new StreamBroken.Rpc(RpcCode.UNAVAILABLE, "draining")), stream.read());
  }

  @Test
  void aStreamThatClosedWithNoFinalFrameOrWithAStatusTheTransportMadeUpIsClosed() {
    script.end(gatewayStatus(RpcCode.OK, ""));
    assertEquals(new Read.Broken(new StreamBroken.Closed()), stream.read());

    ScriptedConversation made = ScriptedConversation.open();
    made.end(new RpcStatus(RpcCode.UNAVAILABLE, "connection reset", false, false));
    assertEquals(
        new Read.Broken(new StreamBroken.Closed()),
        new CallStream(made.conversation(), clock.time()).read());
  }

  @Test
  void aStreamThatCarriesNothingForThreeDefaultKeepalivesIsSilentAndBrokenAtThatMoment() {
    CompletableFuture<Read> reading = Background.run(stream::read);
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(90));

    clock.advance(Duration.ofSeconds(89));

    assertFalse(reading.isDone());
    assertEquals(List.of(at(90)), clock.pending(CallStream.KEEPALIVE_SILENCE));
    clock.advance(Duration.ofSeconds(1));
    assertEquals(
        new Read.Broken(new StreamBroken.Silent(DEFAULT_SILENCE)), Background.await(reading));
  }

  @Test
  void theSilenceAStreamMayKeepIsThreeIntervalsOfTheKeepaliveTheNodeNamed() {
    script.push(Frames.acceptedEvery(Duration.ofSeconds(10)));
    assertInstanceOf(Read.Accepted.class, stream.read());
    CompletableFuture<Read> reading = Background.run(stream::read);
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(30));

    clock.advance(Duration.ofSeconds(30));

    assertEquals(
        new Read.Broken(new StreamBroken.Silent(Duration.ofSeconds(30))),
        Background.await(reading));
  }

  @Test
  void aKeepaliveRestartsTheSilenceFromTheMomentItArrived() {
    CompletableFuture<Read> reading = Background.run(stream::read);
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(90));
    clock.advance(Duration.ofSeconds(60));
    assertEquals(List.of(at(90)), clock.pending(CallStream.KEEPALIVE_SILENCE));

    script.push(Frames.keepalive());
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(150));
    clock.advance(Duration.ofSeconds(89));
    assertFalse(reading.isDone());
    assertEquals(List.of(at(150)), clock.pending(CallStream.KEEPALIVE_SILENCE));
    clock.advance(Duration.ofSeconds(1));
    assertEquals(
        new Read.Broken(new StreamBroken.Silent(DEFAULT_SILENCE)), Background.await(reading));
  }

  @Test
  void aFrameThatArrivesBeforeTheSilenceEndsIsReadAndTheTimerIsDropped() {
    CompletableFuture<Read> reading = Background.run(stream::read);
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(90));

    script.push(Frames.progress(5, "p"));

    assertInstanceOf(Read.Progress.class, Background.await(reading));
    assertEquals(List.of(), clock.pending(CallStream.KEEPALIVE_SILENCE));
  }

  @Test
  void aDetachTellsTheGatewayAndReturnsOnceItClosedTheStream() {
    stream.detach();

    assertEquals(1, script.detaches());
    assertEquals(List.of(), clock.pending(CallStream.DETACH_GRACE));
  }

  @Test
  void aDetachWaitsAtMostTheGraceForTheGatewayToCloseTheStream() {
    ScriptedConversation open = new ScriptedConversation(false);
    CallStream detaching = new CallStream(open.conversation(), clock.time());
    CompletableFuture<Void> detached =
        Background.run(() -> {
          detaching.detach();
          return null;
        });
    clock.awaitPending(CallStream.DETACH_GRACE, at(5));

    clock.advance(Duration.ofSeconds(4));

    assertFalse(detached.isDone());
    assertEquals(List.of(at(5)), clock.pending(CallStream.DETACH_GRACE));
    assertEquals(1, open.detaches());
    clock.advance(Duration.ofSeconds(1));
    Background.await(detached);
    assertTrue(detached.isDone());
  }

  // ------------------------------------------------------------------ the stream of a streaming
  // call

  private StreamRead streamed() {
    return Background.await(Background.run(stream::readStreaming));
  }

  @Test
  void aStreamingCallReadsTheGrantOfUpThatAcceptedNames() {
    script.push(Frames.accepted(Frames.acceptedBody().setUpCredits(7).setUpCreditBytes(900)));

    StreamRead.Accepted read = assertInstanceOf(StreamRead.Accepted.class, streamed());

    assertEquals(CallId.parse(Frames.CALL), read.call().callId());
    assertEquals(7, read.call().upCredits());
    assertEquals(900, read.call().upCreditBytes());
  }

  @Test
  void anAcceptedThatNamesNoGrantOfUpGrantsNothing() {
    script.push(Frames.accepted());

    StreamRead.Accepted read = assertInstanceOf(StreamRead.Accepted.class, streamed());

    assertEquals(0, read.call().upCredits());
    assertEquals(0, read.call().upCreditBytes());
  }

  @Test
  void aStreamingCallReadsItemsCreditsAndTheEndInOrderAndDropsTheKeepalives() {
    script.push(
        Frames.keepalive(),
        Frames.item(1, "a"),
        Frames.keepalive(),
        Frames.credits(2, 30),
        Frames.ok("done"));

    StreamRead.Item item = assertInstanceOf(StreamRead.Item.class, streamed());
    StreamRead.Credits credits = assertInstanceOf(StreamRead.Credits.class, streamed());
    StreamRead.Final ended = assertInstanceOf(StreamRead.Final.class, streamed());

    assertEquals("a", item.item().getPayload().toStringUtf8());
    assertEquals(1, item.item().getSeq());
    assertEquals(2, credits.credits().getItems());
    assertEquals(30, credits.credits().getBytes());
    assertEquals(
        "done",
        new String(
            assertInstanceOf(Completion.Response.class, ended.completion()).payload(),
            java.nio.charset.StandardCharsets.UTF_8));
  }

  @Test
  void aStreamingCallThatIsSentProgressOrABranchIsABrokenProtocolNamingIt() {
    script.push(Frames.progress(5, "p"), Frames.branch(), Frames.empty());

    assertEquals(
        new StreamRead.Violated(
            ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.PROGRESS)),
        streamed());
    assertEquals(
        new StreamRead.Violated(
            ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.BRANCH)),
        streamed());
    assertEquals(new StreamRead.Violated(ProtocolViolation.emptyFrame()), streamed());
  }

  @Test
  void aStreamingCallThatTheNodeMovedOrEndedWithAStatusIsBroken() {
    script.push(Frames.moved("draining"));
    assertEquals(new StreamRead.Broken(new StreamBroken.Moved("draining")), streamed());

    script.end(gatewayStatus(RpcCode.UNAVAILABLE, "gone"));
    assertEquals(
        new StreamRead.Broken(new StreamBroken.Rpc(RpcCode.UNAVAILABLE, "gone")), streamed());
  }

  @Test
  void aStreamingCallThatClosedWithNoFinalFrameIsBrokenClosed() {
    script.end(gatewayStatus(RpcCode.OK, ""));

    assertEquals(new StreamRead.Broken(new StreamBroken.Closed()), streamed());
  }

  @Test
  void aStreamingCallThatIsSilentForThreeKeepalivesIsBrokenSilentAndItsStreamIsDropped() {
    CompletableFuture<StreamRead> reading = Background.run(stream::readStreaming);
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(90));

    clock.advance(Duration.ofSeconds(90));

    assertEquals(
        new StreamRead.Broken(new StreamBroken.Silent(DEFAULT_SILENCE)), Background.await(reading));
    assertEquals(1, script.closes());
  }

  @Test
  void aStreamingCallThatIsNamedAKeepaliveBreaksAfterThreeOfThose() {
    script.push(Frames.acceptedEvery(Duration.ofSeconds(10)));
    assertInstanceOf(StreamRead.Accepted.class, streamed());
    CompletableFuture<StreamRead> reading = Background.run(stream::readStreaming);
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(30));

    clock.advance(Duration.ofSeconds(30));

    assertEquals(
        new StreamRead.Broken(new StreamBroken.Silent(Duration.ofSeconds(30))),
        Background.await(reading));
  }
}
