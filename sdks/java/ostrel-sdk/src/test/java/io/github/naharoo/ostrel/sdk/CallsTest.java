package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.Executed;
import io.github.naharoo.ostrel.sdk.wire.OutcomeCode;
import java.time.Duration;
import java.time.Instant;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

/**
 * How a call is submitted and followed: a call is submitted again only when the node can tell the
 * second submission from a new call, and a call Ostrel accepted is never submitted again, only
 * attached to by its id.
 */
class CallsTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final String OP = "acme.orders.v1.Orders/Create";
  private static final Wait BACKOFF = Wait.named("sdk-resubmission-backoff");
  private static final Wait WINDOW = Wait.named("sdk-resubmission-window");
  private static final Wait CALL_DEADLINE = Wait.named("sdk-call-deadline");
  private static final Wait REATTACH_BACKOFF = Wait.named("sdk-reattach-backoff");
  private static final Wait REATTACH_DEADLINE = Wait.named("sdk-reattach-deadline");
  private static final Wait REATTACH_ATTEMPT = Wait.named("sdk-reattach-attempt");
  private static final RpcStatus CLOSED = new RpcStatus(RpcCode.OK, "", true, false);

  private final ManualTime clock = ManualTime.startingAt(WALL);
  private final ScriptedRpcs rpcs = new ScriptedRpcs();
  private final NumberedTokens source = new NumberedTokens();
  private final Gateway gateway =
      new Gateway(
          rpcs,
          NumberedTokens.over(source, clock),
          Backoff.drawnBy(window -> window),
          clock.time(),
          Bounds.defaults());
  private final Calls calls = new Calls(gateway);

  private static Moment at(Duration since) {
    return Moment.afterStart(since);
  }

  private static CallRequest keyed() {
    return CallRequest.of(OP, new byte[] {1, 2, 3}).keyedByRequest();
  }

  private static CallRequest unkeyed() {
    return CallRequest.of(OP, new byte[] {1, 2, 3});
  }

  private static Asking<Conversation> over(ScriptedConversation stream, long generation) {
    return ScriptedRpcs.answered(stream.conversation(new Generation(generation)), generation);
  }

  private static ScriptedConversation accepted() {
    return ScriptedConversation.open().push(Frames.accepted());
  }

  private static ScriptedConversation broken() {
    return ScriptedConversation.open().end(CLOSED);
  }

  private CompletableFuture<Started> starting(CallRequest request) {
    return Background.run(() -> calls.start(request, Following.RESULT));
  }

  private static Failure failureOf(Started started) {
    Started.Finished finished = assertInstanceOf(Started.Finished.class, started);
    return assertInstanceOf(Completion.Failed.class, finished.completion()).failure();
  }

  private static Failure failureOf(Completion completion) {
    return assertInstanceOf(Completion.Failed.class, completion).failure();
  }

  // ------------------------------------------------------------------ submitting once

  @Test
  void aCallIsAcceptedOnItsFirstSubmission() {
    rpcs.willInvoke(over(accepted(), 1));

    Started started = Background.await(starting(unkeyed()));

    Started.Running running = assertInstanceOf(Started.Running.class, started);
    assertEquals(CallId.parse(Frames.CALL), running.running().call().callId());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aCallThatIsNotKeyedIsNeverSubmittedAgainWhenItsStreamBreaksBeforeAcceptance() {
    rpcs.willInvoke(over(broken(), 1)).willInvoke(over(accepted(), 2));

    Failure failure = failureOf(Background.await(starting(unkeyed())));

    assertEquals(OutcomeCode.UNAVAILABLE.name(), failure.code().name());
    assertEquals(Executed.UNKNOWN.name(), failure.executed().name());
    assertEquals(
        Optional.of(new Interruption.BeforeAccepted(new StreamBroken.Closed())),
        failure.interruption());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aCallThatNamesAKeyButIsNotMarkedKeyedIsNeverSubmittedAgain() {
    CallRequest named = unkeyed().idempotencyKey("order-7");
    rpcs.willInvoke(over(broken(), 1)).willInvoke(over(accepted(), 2));

    failureOf(Background.await(starting(named)));

    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aRequestMayHaveBeenWrittenWhenTheGatewayRefusesItSoAnUnkeyedCallIsSentOnce() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.MAY_BE_WRITTEN, 1))
        .willInvoke(over(accepted(), 2));

    Failure failure = failureOf(Background.await(starting(unkeyed())));

    assertEquals(
        Optional.of(
            new Interruption.BeforeAccepted(
                new StreamBroken.Rpc(RpcCode.UNAVAILABLE, "connection reset"))),
        failure.interruption());
    assertEquals(Executed.UNKNOWN.name(), failure.executed().name());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aRequestNoByteOfReachedANodeIsSentOnceMoreWhateverTheCallIsAndItRunsOnce() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(over(accepted(), 2));

    Started started = Background.await(starting(unkeyed()));

    assertInstanceOf(Started.Running.class, started);
    assertEquals(
        List.of(Link.SHARED, Link.FRESH),
        rpcs.invokes().stream().map(ScriptedRpcs.Invoked::link).toList());
  }

  @Test
  void aFinalFrameBeforeAcceptanceEndsTheCallEvenWhenItIsKeyed() {
    ScriptedConversation rejected =
        ScriptedConversation.open()
            .push(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.THROTTLED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.NO));
    rpcs.willInvoke(over(rejected, 1)).willInvoke(over(accepted(), 2));

    Failure failure = failureOf(Background.await(starting(keyed())));

    assertEquals("THROTTLED", failure.code().name());
    assertEquals(1, rpcs.invokes().size());
  }

  private static final Interruption UNWRITTEN =
      new Interruption.BeforeAccepted(
          new StreamBroken.NeverWritten(RpcCode.UNAVAILABLE, "connection refused"));

  @Test
  void aCallEverySendingOfWhichWasProvedUnwrittenNeverRanWhateverTheCallIs() {
    for (CallRequest call : List.of(unkeyed(), keyed(), unkeyed().idempotencyKey("k"))) {
      ScriptedRpcs scripted = new ScriptedRpcs();
      scripted
          .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
          .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 2))
          .willInvoke(over(accepted(), 3));
      Calls local = callsOver(scripted);

      Failure failure =
          failureOf(Background.await(Background.run(() -> local.start(call, Following.RESULT))));

      assertEquals(Optional.of(UNWRITTEN), failure.interruption());
      assertEquals("UNAVAILABLE", failure.code().name());
      assertEquals("NO", failure.executed().name());
      assertEquals(2, scripted.invokes().size());
    }
  }

  @Test
  void aCallWhoseSecondSendingMayHaveBeenWrittenIsNotKnownToHaveNotRun() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.MAY_BE_WRITTEN, 2));

    Failure failure = failureOf(Background.await(starting(unkeyed())));

    assertEquals("UNKNOWN", failure.executed().name());
  }

  @Test
  void
      aKeyedCallWhoseEarlierSubmissionMayHaveBeenWrittenIsNotKnownToHaveNotRunWhateverComesAfter() {
    rpcs.willInvoke(over(broken(), 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 2))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 3));
    CompletableFuture<Started> starting = starting(keyed());
    clock.awaitPending(BACKOFF, at(Duration.ofMillis(100)));

    clock.advance(Duration.ofMillis(100));

    Failure failure = failureOf(Background.await(starting));
    assertEquals(
        Optional.of(new Interruption.BeforeAccepted(new StreamBroken.Closed())),
        failure.interruption());
    assertEquals("UNKNOWN", failure.executed().name());
    assertEquals(3, rpcs.invokes().size());
  }

  @Test
  void aCallerWithNoTokenNeverRanItsCall() {
    source.failWith(TokenException.endpointUnreachable("down"));

    Failure failure = failureOf(Background.await(starting(keyed())));

    assertEquals("REJECTED", failure.code().name());
    assertEquals("NO", failure.executed().name());
    assertEquals(List.of(), rpcs.invokes());
  }

  @Test
  void anEmptyKeyIsRefusedBeforeAnythingIsSent() {
    Failure failure = failureOf(Background.await(starting(unkeyed().idempotencyKey(""))));

    assertEquals(
        Optional.of(
            new Interruption.InvalidRequest(
                "the idempotency key of `acme.orders.v1.Orders/Create` is empty")),
        failure.interruption());
    assertEquals("NO", failure.executed().name());
    assertEquals(List.of(), rpcs.invokes());
  }

  // ------------------------------------------------------------------ submitting again

  @Test
  void aKeyedCallIsSubmittedAgainWithTheSameHeaderAfterABreakBeforeAcceptance() {
    rpcs.willInvoke(over(broken(), 1)).willInvoke(over(accepted(), 2));
    CompletableFuture<Started> starting = starting(keyed().idempotencyKey("k-1"));
    clock.awaitPending(BACKOFF, at(Duration.ofMillis(100)));

    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Started.Running.class, Background.await(starting));
    List<CallHeader> headers = rpcs.invokes().stream().map(ScriptedRpcs.Invoked::header).toList();
    assertEquals(2, headers.size());
    assertEquals(headers.get(0), headers.get(1));
    assertEquals("k-1", headers.get(0).getIdempotencyKey());
  }

  @Test
  void theConnectionAKeyedCallBrokeOnIsAbandonedBeforeItIsSubmittedAgain() {
    rpcs.willInvoke(over(broken(), 1)).willInvoke(over(accepted(), 2));
    CompletableFuture<Started> starting = starting(keyed());
    clock.awaitPending(BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Started.Running.class, Background.await(starting));

    assertEquals(List.of(Optional.of(new Generation(1))), rpcs.abandoned());
  }

  @Test
  void
      aConnectionNoNodeAnsweredOnIsAbandonedOnceByTheAttemptAndNotAgainBeforeTheCallIsSubmittedAgain() {
    Asking<Conversation> silent = ScriptedRpcs.held(1);
    rpcs.willInvoke(silent).willInvoke(over(accepted(), 2));
    CompletableFuture<Started> starting = starting(keyed());
    rpcs.awaitInvokes(1);
    silent.connected().complete(null);
    clock.awaitPending(Gateway.RPC_ATTEMPT, at(Duration.ofSeconds(10)));
    clock.advance(Duration.ofSeconds(10));
    clock.awaitPending(BACKOFF, at(Duration.ofMillis(10_100)));
    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Started.Running.class, Background.await(starting));

    assertEquals(List.of(Optional.of(new Generation(1))), rpcs.abandoned());
  }

  @Test
  void aKeyedCallIsSubmittedFourTimesInAllWithAGrowingWaitBetweenThem() {
    for (long generation = 1; generation <= 5; generation++) {
      rpcs.willInvoke(over(broken(), generation));
    }
    CompletableFuture<Started> starting = starting(keyed());

    for (long millis : new long[] {100, 200, 400}) {
      clock.awaitPending(BACKOFF, Moment.afterStart(clock.now().sinceStart().plusMillis(millis)));
      clock.advance(Duration.ofMillis(millis));
    }

    Failure failure = failureOf(Background.await(starting));
    assertEquals(
        Optional.of(new Interruption.BeforeAccepted(new StreamBroken.Closed())),
        failure.interruption());
    assertEquals(4, rpcs.invokes().size());
  }

  @Test
  void aSendingProvedUnwrittenCountsTowardNoSubmission() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(over(broken(), 2))
        .willInvoke(over(broken(), 3))
        .willInvoke(over(broken(), 4))
        .willInvoke(over(broken(), 5))
        .willInvoke(over(accepted(), 6));
    CompletableFuture<Started> starting = starting(keyed());

    for (long millis : new long[] {100, 200, 400}) {
      clock.awaitPending(BACKOFF, Moment.afterStart(clock.now().sinceStart().plusMillis(millis)));
      clock.advance(Duration.ofMillis(millis));
    }

    failureOf(Background.await(starting));
    assertEquals(5, rpcs.invokes().size());
  }

  @Test
  void aKeyedCallIsSubmittedAgainAfterEachBreakBeforeAcceptanceThatAnotherSubmissionMayNotMeet() {
    List<RpcStatus> gatewayAnswers =
        List.of(
            ScriptedRpcs.GATEWAY_UNAVAILABLE,
            new RpcStatus(RpcCode.UNAVAILABLE, "gone", false, false));
    for (RpcStatus status : gatewayAnswers) {
      ScriptedRpcs scripted = new ScriptedRpcs();
      Calls local = callsOver(scripted);
      scripted.willInvoke(ScriptedRpcs.failed(status, 1)).willInvoke(over(accepted(), 2));
      CompletableFuture<Started> starting =
          Background.run(() -> local.start(keyed(), Following.RESULT));
      clock.awaitPending(BACKOFF, Moment.afterStart(clock.now().sinceStart().plusMillis(100)));
      clock.advance(Duration.ofMillis(100));
      assertInstanceOf(Started.Running.class, Background.await(starting), status.message());
      assertEquals(2, scripted.invokes().size(), status.message());
    }
  }

  private Calls callsOver(ScriptedRpcs scripted) {
    return new Calls(
        new Gateway(
            scripted,
            NumberedTokens.over(new NumberedTokens(), clock),
            Backoff.drawnBy(window -> window),
            clock.time(),
            Bounds.defaults()));
  }

  @Test
  void aKeyedCallIsNotSubmittedAgainAfterABreakThatIsNotOfTheKindAnotherSubmissionMayPass() {
    List<ScriptedConversation> unrepeatable =
        List.of(
            ScriptedConversation.open().push(Frames.empty()),
            ScriptedConversation.open().end(new RpcStatus(RpcCode.INTERNAL, "boom", true, false)),
            ScriptedConversation.open().push(Frames.progress(1, "early")));
    for (ScriptedConversation stream : unrepeatable) {
      ScriptedRpcs scripted = new ScriptedRpcs();
      Calls local = callsOver(scripted);
      scripted.willInvoke(over(stream, 1)).willInvoke(over(accepted(), 2));

      Started started =
          Background.await(Background.run(() -> local.start(keyed(), Following.RESULT)));

      assertInstanceOf(Started.Finished.class, started);
      assertEquals(1, scripted.invokes().size());
    }
  }

  @Test
  void aKeyedCallWhoseNodeMovedItBeforeAcceptanceIsSubmittedAgain() {
    rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.moved("rolling")), 1))
        .willInvoke(over(accepted(), 2));
    CompletableFuture<Started> starting = starting(keyed());
    clock.awaitPending(BACKOFF, at(Duration.ofMillis(100)));

    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Started.Running.class, Background.await(starting));
    assertEquals(2, rpcs.invokes().size());
  }

  @Test
  void aKeyedCallWhoseStreamWentSilentBeforeAcceptanceIsNotSubmittedAgain() {
    rpcs.willInvoke(over(ScriptedConversation.open(), 1)).willInvoke(over(accepted(), 2));
    CompletableFuture<Started> starting = starting(keyed());
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(Duration.ofSeconds(90)));

    clock.advance(Duration.ofSeconds(90));

    Failure failure = failureOf(Background.await(starting));
    assertEquals(
        Optional.of(
            new Interruption.BeforeAccepted(new StreamBroken.Silent(Duration.ofSeconds(90)))),
        failure.interruption());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aSubmissionAgainIsNotMadeOnceTheWindowOfResubmissionIsOver() {
    ScriptedConversation first = ScriptedConversation.open();
    rpcs.willInvoke(over(first, 1)).willInvoke(over(accepted(), 2));
    CompletableFuture<Started> starting = starting(keyed());
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(Duration.ofSeconds(90)));
    clock.advance(Duration.ofMillis(59_950));
    first.end(CLOSED);

    clock.awaitPending(BACKOFF, at(Duration.ofSeconds(60)));
    clock.advance(Duration.ofMillis(49));

    assertFalse(starting.isDone());
    assertEquals(List.of(at(Duration.ofSeconds(60))), clock.pending(BACKOFF));
    clock.advance(Duration.ofMillis(1));
    Failure failure = failureOf(Background.await(starting));
    assertEquals(
        Optional.of(new Interruption.BeforeAccepted(new StreamBroken.Closed())),
        failure.interruption());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void theTimeoutOfTheCallBoundsEverySubmissionAndTheNextCarriesWhatIsLeftOfIt() {
    ScriptedConversation first = ScriptedConversation.open();
    rpcs.willInvoke(over(first, 1)).willInvoke(over(accepted(), 2));
    CompletableFuture<Started> starting = starting(keyed().timeout(Duration.ofSeconds(30)));
    clock.awaitPending(CALL_DEADLINE, at(Duration.ofSeconds(30)));
    clock.advance(Duration.ofSeconds(4));
    first.end(CLOSED);

    clock.awaitPending(BACKOFF, at(Duration.ofMillis(4_100)));
    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Started.Running.class, Background.await(starting));
    assertEquals(
        Frames.duration(Duration.ofSeconds(30)), rpcs.invokes().get(0).header().getTimeout());
    assertEquals(
        Frames.duration(Duration.ofMillis(25_900)), rpcs.invokes().get(1).header().getTimeout());
  }

  @Test
  void aCallThatNothingAcceptsBeforeItsTimeoutEndsDeadlineExceededWithItsExecutionUnknown() {
    rpcs.willInvoke(over(ScriptedConversation.open(), 1));
    CompletableFuture<Started> starting = starting(keyed().timeout(Duration.ofSeconds(30)));
    clock.awaitPending(CALL_DEADLINE, at(Duration.ofSeconds(30)));
    clock.advance(Duration.ofSeconds(29));

    assertFalse(starting.isDone());
    assertEquals(List.of(at(Duration.ofSeconds(30))), clock.pending(CALL_DEADLINE));
    clock.advance(Duration.ofSeconds(1));

    Failure failure = failureOf(Background.await(starting));
    assertEquals("DEADLINE_EXCEEDED", failure.code().name());
    assertEquals("UNKNOWN", failure.executed().name());
    assertEquals(Optional.of(new Interruption.DeadlinePassed()), failure.interruption());
  }

  @Test
  void aCallThatCannotOpenItsStreamBeforeTheWindowClosesEndsAsTheBreakThatCameBefore() {
    ScriptedConversation first = ScriptedConversation.open();
    rpcs.willInvoke(over(first, 1)).willInvoke(ScriptedRpcs.held(2));
    CompletableFuture<Started> starting = starting(keyed());
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(Duration.ofSeconds(90)));
    clock.advance(Duration.ofSeconds(59));
    first.end(CLOSED);
    clock.awaitPending(BACKOFF, at(Duration.ofMillis(59_100)));
    clock.advance(Duration.ofMillis(100));
    rpcs.awaitInvokes(2);

    clock.awaitPending(WINDOW, at(Duration.ofSeconds(60)));
    clock.advance(Duration.ofMillis(900));

    Failure failure = failureOf(Background.await(starting));
    assertEquals(
        Optional.of(new Interruption.BeforeAccepted(new StreamBroken.Closed())),
        failure.interruption());
  }

  @Test
  void aCallIsNeverSubmittedAgainOnceItWasAcceptedItIsAttachedToInstead() {
    ScriptedConversation stream = accepted();
    rpcs.willInvoke(over(stream, 1))
        .willAttach(
            over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("done")), 2));
    Started.Running running =
        assertInstanceOf(Started.Running.class, Background.await(starting(keyed())));
    stream.end(CLOSED);

    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Completion.Response.class, Background.await(result));
    assertEquals(1, rpcs.invokes().size());
    assertEquals(1, rpcs.attaches().size());
    assertEquals(Frames.CALL, rpcs.attaches().get(0).header().getCallId());
  }

  // ------------------------------------------------------------------ re-attaching

  private Started.Running accept(ScriptedConversation stream) {
    rpcs.willInvoke(over(stream, 1));
    return assertInstanceOf(Started.Running.class, Background.await(starting(unkeyed())));
  }

  @Test
  void aReAttachWaitsTheBackoffOfItsFailureAndNamesWhatIsLeftOfTheDeadline() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    rpcs.willAttach(over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("x")), 2));
    stream.end(CLOSED);

    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    assertEquals(List.of(), rpcs.attaches());
    clock.advance(Duration.ofMillis(100));

    Background.await(result);
    assertEquals(
        Frames.duration(Duration.ofMillis(299_900)), rpcs.attaches().get(0).header().getTimeout());
    assertEquals("", rpcs.attaches().get(0).header().getExpectedOp());
    assertEquals(Following.RESULT, rpcs.attaches().get(0).following());
  }

  @Test
  void theBackoffOfReAttachesGrowsWithEveryBreakAndIsNotResetWhileOneResultWaits() {
    ScriptedConversation first = accepted();
    Started.Running running = accept(first);
    ScriptedConversation second = ScriptedConversation.open().push(Frames.accepted());
    ScriptedConversation third =
        ScriptedConversation.open().push(Frames.accepted(), Frames.ok("late"));
    rpcs.willAttach(over(second, 2)).willAttach(over(third, 3));
    first.end(CLOSED);

    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    rpcs.awaitAttaches(1);
    second.end(CLOSED);

    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(300)));
    clock.advance(Duration.ofMillis(199));
    assertEquals(1, rpcs.attaches().size());
    assertEquals(List.of(at(Duration.ofMillis(300))), clock.pending(REATTACH_BACKOFF));
    clock.advance(Duration.ofMillis(1));

    assertInstanceOf(Completion.Response.class, Background.await(result));
    assertEquals(2, rpcs.attaches().size());
  }

  @Test
  void aCallWhoseDeadlinePassedWhileItsStreamWasBrokenEndsDeadlineExceededWithNoAttach() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    clock.advance(Duration.ofSeconds(301));
    stream.end(CLOSED);

    Completion completion =
        Background.await(Background.run(() -> running.running().result(r -> {})));

    Failure failure = failureOf(completion);
    assertEquals("DEADLINE_EXCEEDED", failure.code().name());
    assertEquals("UNKNOWN", failure.executed().name());
    assertEquals(Optional.of(new Interruption.DeadlinePassed()), failure.interruption());
    assertEquals(List.of(), rpcs.attaches());
  }

  @Test
  void theWaitBeforeAReAttachNeverOutlastsWhatIsLeftOfTheDeadline() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    clock.advance(Duration.ofMillis(299_950));
    stream.end(CLOSED);

    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));

    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMinutes(5)));
    clock.advance(Duration.ofMillis(50));
    Failure failure = failureOf(Background.await(result));
    assertEquals(Optional.of(new Interruption.DeadlinePassed()), failure.interruption());
    assertEquals(List.of(), rpcs.attaches());
  }

  @Test
  void aReAttachNoNodeAnsweredIsGivenUpAtTheBoundOfAnAttemptAndTriedAgain() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    Asking<Conversation> silent = ScriptedRpcs.held(2);
    rpcs.willAttach(silent)
        .willAttach(over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("x")), 3));
    stream.end(CLOSED);
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    rpcs.awaitAttaches(1);

    silent.connected().complete(null);
    clock.awaitPending(REATTACH_ATTEMPT, at(Duration.ofMillis(10_100)));
    clock.advance(Duration.ofSeconds(10));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(10_300)));
    clock.advance(Duration.ofMillis(200));

    assertInstanceOf(Completion.Response.class, Background.await(result));
    assertEquals(2, rpcs.attaches().size());
    assertEquals(List.of(Optional.of(new Generation(2))), rpcs.abandoned());
  }

  @Test
  void aReAttachTheDeadlineOutlastsEndsDeadlineExceeded() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    Asking<Conversation> hung = ScriptedRpcs.held(2);
    rpcs.willAttach(hung);
    stream.end(CLOSED);
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    rpcs.awaitAttaches(1);
    clock.awaitPending(REATTACH_DEADLINE, at(Duration.ofMinutes(5)));
    clock.advance(Duration.ofMillis(299_899));

    assertFalse(result.isDone());
    clock.advance(Duration.ofMillis(1));

    Failure failure = failureOf(Background.await(result));
    assertEquals(Optional.of(new Interruption.DeadlinePassed()), failure.interruption());
  }

  @Test
  void aReAttachTheGatewayRefusesForGoodEndsUnavailableWithItsExecutionUnknown() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    rpcs.willAttach(
        ScriptedRpcs.failed(new RpcStatus(RpcCode.NOT_FOUND, "no such call", true, false), 2));
    stream.end(CLOSED);
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    Failure failure = failureOf(Background.await(result));

    assertEquals("UNAVAILABLE", failure.code().name());
    assertEquals("UNKNOWN", failure.executed().name());
    assertEquals(
        Optional.of(
            new Interruption.Reattach(new StreamBroken.Rpc(RpcCode.NOT_FOUND, "no such call"))),
        failure.interruption());
  }

  @Test
  void aReAttachTheGatewayRefusedForNowIsTriedAgain() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    rpcs.willAttach(ScriptedRpcs.failed(ScriptedRpcs.GATEWAY_UNAVAILABLE, 2))
        .willAttach(over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("x")), 3));
    stream.end(CLOSED);
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(300)));
    clock.advance(Duration.ofMillis(200));

    assertInstanceOf(Completion.Response.class, Background.await(result));
    assertEquals(2, rpcs.attaches().size());
  }

  @Test
  void aCallerWhoseTokenCannotBeFetchedWhileReAttachingKnowsNothingOfWhatTheCallDid() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    stream.end(CLOSED);
    gateway.renewToken();
    source.failWith(TokenException.endpointUnreachable("down"));
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    Failure failure = failureOf(Background.await(result));

    assertEquals("UNAVAILABLE", failure.code().name());
    assertEquals("UNKNOWN", failure.executed().name());
    assertInstanceOf(
        Interruption.AttachUnauthenticated.class, failure.interruption().orElseThrow());
  }

  @Test
  void aStreamSilentForThreeKeepalivesIsReAttachedTo() {
    ScriptedConversation stream =
        ScriptedConversation.open().push(Frames.acceptedEvery(Duration.ofSeconds(10)));
    Started.Running running = accept(stream);
    rpcs.willAttach(over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("x")), 2));
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(Duration.ofSeconds(30)));
    clock.advance(Duration.ofSeconds(29));
    assertEquals(0, rpcs.attaches().size());
    assertEquals(List.of(at(Duration.ofSeconds(30))), clock.pending(CallStream.KEEPALIVE_SILENCE));
    clock.advance(Duration.ofSeconds(1));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(30_100)));
    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Completion.Response.class, Background.await(result));
  }

  @Test
  void aKeepaliveIntervalBelowASecondIsReadAsASecondSoTheSilenceBoundIsThreeSeconds() {
    ScriptedConversation stream =
        ScriptedConversation.open().push(Frames.acceptedEvery(Duration.ofMillis(100)));
    Started.Running running = accept(stream);
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));

    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(Duration.ofSeconds(3)));
    clock.advance(Duration.ofMillis(2_999));

    assertEquals(List.of(at(Duration.ofSeconds(3))), clock.pending(CallStream.KEEPALIVE_SILENCE));
    assertFalse(result.isDone());
    stream.end(CLOSED);
  }

  @Test
  void aKeepaliveIntervalAboveAnHourIsReadAsAnHourSoTheSilenceBoundIsThreeHours() {
    ScriptedConversation stream =
        ScriptedConversation.open().push(Frames.acceptedEvery(Duration.ofHours(5)));
    Started.Running running = accept(stream);
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));

    clock.awaitPending(CallStream.KEEPALIVE_SILENCE, at(Duration.ofHours(3)));
    assertFalse(result.isDone());
    stream.end(CLOSED);
  }

  // ------------------------------------------------------------------ what the stream says

  @Test
  void aReportRepeatedByAReAttachedStreamIsHandedOverOnce() {
    ScriptedConversation first = accepted().push(Frames.progress(10, "packing"));
    Started.Running running = accept(first);
    rpcs.willAttach(
        over(
            ScriptedConversation.open()
                .push(
                    Frames.accepted(),
                    Frames.progress(10, "packing"),
                    Frames.progress(60, "shipping"),
                    Frames.ok("done")),
            2));
    first.end(CLOSED);
    List<ProgressReport> reports = new ArrayList<>();
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(reports::add));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    assertInstanceOf(Completion.Response.class, Background.await(result));
    assertEquals(
        List.of(
            new ProgressReport(Optional.of(10), "packing", Optional.empty()),
            new ProgressReport(Optional.of(60), "shipping", Optional.empty())),
        reports);
  }

  @Test
  void aSecondAcceptedOnTheSameStreamIsABrokenProtocol() {
    Started.Running running = accept(accepted().push(Frames.accepted()));

    Failure failure =
        failureOf(Background.await(Background.run(() -> running.running().result(r -> {}))));

    assertEquals("INTERNAL", failure.code().name());
    assertEquals(
        Optional.of(new Interruption.Protocol(ProtocolViolation.acceptedTwice())),
        failure.interruption());
    assertEquals(List.of(), rpcs.attaches());
  }

  @Test
  void anAttachStreamThatAcceptsAnotherCallIsABrokenProtocol() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);
    String other = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70";
    rpcs.willAttach(
        over(
            ScriptedConversation.open()
                .push(Frames.accepted(Frames.acceptedBody().setCallId(other))),
            2));
    stream.end(CLOSED);
    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, at(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    Failure failure = failureOf(Background.await(result));

    assertEquals(
        Optional.of(new Interruption.Protocol(ProtocolViolation.attachedAnotherCall(other))),
        failure.interruption());
  }

  @Test
  void aDetachLeavesTheCallRunningAndTellsTheGateway() {
    ScriptedConversation stream = accepted();
    Started.Running running = accept(stream);

    running.running().detach();

    assertEquals(1, stream.detaches());
  }

  @Test
  void aDetachOfAStreamTheNodeDoesNotCloseReturnsOnceTheGraceHasPassedAndLetsGoOfTheStream() {
    ScriptedConversation stream = new ScriptedConversation(false).push(Frames.accepted());
    Started.Running running = accept(stream);

    CompletableFuture<Void> detaching =
        Background.run(() -> {
          running.running().detach();
          return null;
        });
    clock.awaitPending(CallStream.DETACH_GRACE, at(Duration.ofSeconds(5)));
    clock.advance(Duration.ofMillis(4_999));

    assertFalse(detaching.isDone());
    assertEquals(List.of(at(Duration.ofSeconds(5))), clock.pending(CallStream.DETACH_GRACE));
    assertEquals(0, stream.closes());
    clock.advance(Duration.ofMillis(1));
    Background.await(detaching);
    assertEquals(1, stream.detaches());
    assertEquals(1, stream.closes());
  }

  @Test
  void aCancelNamesTheCallAndItsReason() throws Exception {
    Started.Running running = accept(accepted());
    rpcs.willCancel(
        ScriptedRpcs.answered(
            io.github.naharoo.ostrel.sdk.wire.CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp(OP)
                .setState(io.github.naharoo.ostrel.sdk.wire.CallState.RUNNING)
                .setCancelRequested(true)
                .build(),
            1));

    CallSnapshot snapshot = running.running().cancel("changed my mind");

    assertTrue(snapshot.cancelRequested());
    assertEquals(Frames.CALL, rpcs.cancels().get(0).getCallId());
    assertEquals("changed my mind", rpcs.cancels().get(0).getReason());
  }
}
