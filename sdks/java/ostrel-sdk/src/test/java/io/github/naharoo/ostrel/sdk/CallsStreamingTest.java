package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.StreamingFixture.at;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.util.List;
import java.util.Optional;
import java.util.OptionalLong;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

/**
 * How a streaming call is opened: sent once, never submitted again, bounded on every wait for what
 * a node may never send, and the stream it was opened on is closed when no call came of it.
 */
class CallsStreamingTest {
  private static final RpcStatus CLOSED = new RpcStatus(RpcCode.OK, "", true, false);

  private final StreamingFixture fixture = new StreamingFixture();

  private static Failure failed(Either<StreamingCall.Opened, Failure> result) {
    assertInstanceOf(Either.Right.class, result);
    return ((Either.Right<StreamingCall.Opened, Failure>) result).value();
  }

  private static StreamingCall.Opened opened(Either<StreamingCall.Opened, Failure> result) {
    assertInstanceOf(Either.Left.class, result);
    return ((Either.Left<StreamingCall.Opened, Failure>) result).value();
  }

  private Either<StreamingCall.Opened, Failure> open(CallRequest request) {
    return Background.await(Background.run(() -> fixture.calls.openStreaming(request)));
  }

  @Test
  void aStreamingCallIsOpenedOnceAndAcceptedWithTheGrantOfUp() {
    ScriptedConversation script = StreamingFixture.accepting(7, 900);
    fixture.willOpen(script);

    StreamingCall.Opened opened = opened(open(StreamingFixture.opening()));

    assertEquals(CallId.parse(Frames.CALL), opened.call().callId());
    assertEquals(7, opened.call().upCredits());
    assertEquals(900, opened.call().upCreditBytes());
    assertEquals(OptionalLong.empty(), opened.firstItemLength());
    assertEquals(1, fixture.rpcs.streamings().size());
    assertEquals(List.of(), fixture.rpcs.invokes());
    assertEquals(0, script.closes());
  }

  @Test
  void anOpeningCarriesNoPayloadInItsHeaderAndAFirstItemCarriesItsBytes() {
    fixture.willOpen(StreamingFixture.accepting(1, 1));
    fixture.willOpen(StreamingFixture.accepting(1, 1));
    fixture.willOpen(StreamingFixture.accepting(1, 1));

    StreamingCall.Opened none = opened(open(StreamingFixture.opening()));
    StreamingCall.Opened first = opened(open(StreamingFixture.withItem("abc")));
    StreamingCall.Opened empty = opened(open(StreamingFixture.withItem("")));

    assertFalse(fixture.rpcs.streamings().get(0).header().hasPayload());
    assertEquals(OptionalLong.empty(), none.firstItemLength());
    assertEquals("abc", fixture.rpcs.streamings().get(1).header().getPayload().toStringUtf8());
    assertEquals(OptionalLong.of(3), first.firstItemLength());
    assertTrue(fixture.rpcs.streamings().get(2).header().hasPayload());
    assertEquals(OptionalLong.of(0), empty.firstItemLength());
  }

  @Test
  void aStreamThatBreaksBeforeAcceptanceEndsTheCallAndIsNeverSubmittedAgainWhateverTheCall() {
    fixture.willOpen(ScriptedConversation.open().end(CLOSED));
    fixture.willOpen(StreamingFixture.accepting(1, 1));
    CallRequest keyed = StreamingFixture.withItem("x").keyedByRequest();

    Failure failure = failed(open(keyed));

    assertEquals(
        Optional.of(new Interruption.BeforeAccepted(new StreamBroken.Closed())),
        failure.interruption());
    assertEquals(OutcomeCode.UNAVAILABLE, failure.code());
    assertEquals(Executed.UNKNOWN, failure.executed());
    assertEquals(1, fixture.rpcs.streamings().size());
  }

  @Test
  void aRequestNoByteOfReachedANodeIsNotSentAgainAndTheCallIsNotReportedNotExecuted() {
    fixture.rpcs.willInvokeStreaming(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1));
    fixture.willOpen(StreamingFixture.accepting(1, 1));

    Failure failure = failed(open(StreamingFixture.opening()));

    assertEquals(
        Optional.of(
            new Interruption.BeforeAccepted(
                new StreamBroken.Rpc(RpcCode.UNAVAILABLE, "connection refused"))),
        failure.interruption());
    assertEquals(Executed.UNKNOWN, failure.executed());
    assertEquals(1, fixture.rpcs.streamings().size());
  }

  @Test
  void aCallerWithNoTokenSendsNothingAndTheCallNeverRan() {
    fixture.tokens.failWith(TokenException.endpointUnreachable("down"));

    Failure failure = failed(open(StreamingFixture.opening()));

    assertEquals(OutcomeCode.REJECTED, failure.code());
    assertEquals(RejectReason.UNAUTHENTICATED, failure.rejectReason());
    assertEquals(Executed.NO, failure.executed());
    assertEquals(List.of(), fixture.rpcs.streamings());
  }

  @Test
  void aCallTheNodeRefusesAtAdmissionEndsWithTheOutcomeItDecidedAndItsStreamIsClosed() {
    ScriptedConversation script =
        ScriptedConversation.open()
            .push(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.REJECTED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.NO));
    fixture.willOpen(script);

    Failure failure = failed(open(StreamingFixture.opening()));

    assertEquals(OutcomeCode.REJECTED, failure.code());
    assertEquals(Executed.NO, failure.executed());
    assertEquals(Optional.empty(), failure.interruption());
    assertEquals(1, script.closes());
  }

  @Test
  void aCallThatEndsOkOrWithADeclaredErrorBeforeItWasAcceptedBreaksTheProtocol() {
    ScriptedConversation ok = ScriptedConversation.open().push(Frames.ok(""));
    ScriptedConversation declared = ScriptedConversation.open().push(Frames.appError("t", "p"));
    fixture.willOpen(ok);
    fixture.willOpen(declared);

    Failure first = failed(open(StreamingFixture.opening()));
    Failure second = failed(open(StreamingFixture.opening()));

    Optional<Interruption> expected =
        Optional.of(new Interruption.Protocol(ProtocolViolation.completedBeforeAccepted()));
    assertEquals(expected, first.interruption());
    assertEquals(expected, second.interruption());
    assertEquals(1, ok.closes());
    assertEquals(1, declared.closes());
  }

  @Test
  void anItemOrCreditsOrProgressBeforeTheCallWasAcceptedBreakTheProtocolAndTheStreamIsClosed() {
    ScriptedConversation item = ScriptedConversation.open().push(Frames.item(1, "a"));
    ScriptedConversation credits = ScriptedConversation.open().push(Frames.credits(1, 1));
    ScriptedConversation progress = ScriptedConversation.open().push(Frames.progress(5, "p"));
    fixture.willOpen(item);
    fixture.willOpen(credits);
    fixture.willOpen(progress);

    Failure first = failed(open(StreamingFixture.opening()));
    Failure second = failed(open(StreamingFixture.opening()));
    Failure third = failed(open(StreamingFixture.opening()));

    assertEquals(
        Optional.of(
            new Interruption.Protocol(
                ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.ITEM))),
        first.interruption());
    assertEquals(
        Optional.of(
            new Interruption.Protocol(
                ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.CREDITS))),
        second.interruption());
    assertEquals(
        Optional.of(
            new Interruption.Protocol(
                ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.PROGRESS))),
        third.interruption());
    assertEquals(1, item.closes());
    assertEquals(1, credits.closes());
    assertEquals(1, progress.closes());
  }

  @Test
  void aCallTheNodeMovedBeforeItWasAcceptedIsBrokenAndNotSubmittedAgain() {
    ScriptedConversation script = ScriptedConversation.open().push(Frames.moved("draining"));
    fixture.willOpen(script);
    fixture.willOpen(StreamingFixture.accepting(1, 1));

    Failure failure = failed(open(StreamingFixture.opening()));

    assertEquals(
        Optional.of(new Interruption.BeforeAccepted(new StreamBroken.Moved("draining"))),
        failure.interruption());
    assertEquals(1, fixture.rpcs.streamings().size());
    assertEquals(1, script.closes());
  }

  @Test
  void aNodeThatNeverAcceptsTheCallIsGivenUpAfterThreeKeepalivesAndTheFailureNamesTheSilence() {
    ScriptedConversation silent = ScriptedConversation.open();
    fixture.willOpen(silent);
    CompletableFuture<Either<StreamingCall.Opened, Failure>> opening =
        Background.run(() -> fixture.calls.openStreaming(StreamingFixture.opening()));
    fixture.clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(90));

    fixture.clock.advance(Duration.ofSeconds(89));
    assertFalse(opening.isDone());
    fixture.clock.advance(Duration.ofSeconds(1));

    Failure failure = failed(Background.await(opening));
    assertEquals(
        Optional.of(
            new Interruption.BeforeAccepted(new StreamBroken.Silent(Duration.ofSeconds(90)))),
        failure.interruption());
    assertEquals(Executed.UNKNOWN, failure.executed());
    assertEquals(
        "the call's stream broke before Ostrel accepted the call, which may have admitted it"
            + " already: the call's stream carried no frame for 90s, so the gateway serving it is"
            + " gone",
        failure.detail());
    assertEquals(1, silent.closes());
  }
}
