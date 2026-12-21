package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.GetCallRequest;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

/**
 * How a call's first rpc is sent, and above all when it is sent again: a request is sent again only
 * when no byte of it could have reached a node, because any other second sending runs the op twice.
 */
class GatewayTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final Wait RPC_ATTEMPT = Gateway.RPC_ATTEMPT;

  private final ManualTime clock = ManualTime.startingAt(WALL);
  private final ScriptedRpcs rpcs = new ScriptedRpcs();
  private final NumberedTokens source = new NumberedTokens();
  private final Gateway gateway =
      new Gateway(
          rpcs,
          NumberedTokens.over(source, clock),
          Backoff.drawnBy(window -> Duration.ZERO),
          clock.time(),
          Bounds.defaults());

  private static Moment at(long seconds) {
    return Moment.afterStart(Duration.ofSeconds(seconds));
  }

  private static CallHeader header() {
    return CallHeader.newBuilder().setOp("acme.orders.v1.Orders/Create").build();
  }

  private static CallHeader headerWithTimeout(long seconds) {
    return header().toBuilder().setTimeout(Frames.duration(Duration.ofSeconds(seconds))).build();
  }

  private static Asking<Conversation> opened(long generation) {
    return ScriptedRpcs.answered(
        ScriptedConversation.open().conversation(new Generation(generation)), generation);
  }

  private RpcFailed invokeFails(CallHeader header) {
    return assertThrows(RpcFailed.class, () -> gateway.invoke(header, Following.RESULT));
  }

  @Test
  void anInvokeIsSentOnTheSharedConnectionWithTheTokenTheClientHolds() throws Exception {
    rpcs.willInvoke(opened(1));

    Conversation conversation = gateway.invoke(header(), Following.RESULT);

    assertNotNull(conversation);
    assertEquals(
        List.of(
            new ScriptedRpcs.Invoked(
                header(), new AccessToken("tok-1"), Following.RESULT, Link.SHARED)),
        rpcs.invokes());
    assertEquals(1, source.issued());
  }

  @Test
  void aRequestNoByteOfCouldHaveReachedANodeIsSentOnceMoreOnAConnectionOfItsOwn() throws Exception {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1)).willInvoke(opened(2));

    Conversation conversation = gateway.invoke(header(), Following.RESULT);

    assertEquals(2, conversation.generation().id());
    assertEquals(
        List.of(Link.SHARED, Link.FRESH),
        rpcs.invokes().stream().map(ScriptedRpcs.Invoked::link).toList());
    assertEquals(rpcs.invokes().get(0).header(), rpcs.invokes().get(1).header());
  }

  @Test
  void theSendingOnAFreshConnectionCarriesWhatIsLeftOfTheTimeoutOfTheCall() throws Exception {
    Asking<Conversation> first = ScriptedRpcs.held(1);
    held.add(first);
    rpcs.willInvoke(first).willInvoke(opened(2));
    CompletableFuture<Conversation> invoking =
        Background.run(() -> {
          try {
            return gateway.invoke(headerWithTimeout(30), Following.RESULT);
          } catch (RpcFailed failed) {
            throw new AssertionError(failed);
          }
        });
    rpcs.awaitInvokes(1);
    clock.advance(Duration.ofSeconds(4));

    failFirstInvoke(ScriptedRpcs.NEVER_WRITTEN);

    Background.await(invoking);
    assertEquals(
        Frames.duration(Duration.ofSeconds(26)), rpcs.invokes().get(1).header().getTimeout());
    assertEquals(
        Frames.duration(Duration.ofSeconds(30)), rpcs.invokes().get(0).header().getTimeout());
  }

  private final List<Asking<Conversation>> held = new java.util.ArrayList<>();

  /** Ends the first invoke the test held open, as a connection that could not be made does. */
  private void failFirstInvoke(RpcStatus status) {
    heldInvoke().answer().completeExceptionally(new RpcStatusException(status));
  }

  private Asking<Conversation> heldInvoke() {
    return held.get(0);
  }

  @Test
  void aCallWithNoTimeLeftIsNotSentAgainAndFailsAsTheFirstSendingDid() {
    Asking<Conversation> first = ScriptedRpcs.held(1);
    held.add(first);
    rpcs.willInvoke(first);
    CompletableFuture<RpcFailed> invoking = Background.run(() -> invokeFails(headerWithTimeout(4)));
    rpcs.awaitInvokes(1);
    clock.advance(Duration.ofSeconds(4));

    failFirstInvoke(ScriptedRpcs.NEVER_WRITTEN);

    RpcFailed failed = Background.await(invoking);
    assertEquals(RpcFailed.Kind.UNWRITTEN, failed.kind());
    assertEquals(RpcCode.UNAVAILABLE, failed.code());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aCallWithNoTimeoutIsSentAgainUnchanged() throws Exception {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1)).willInvoke(opened(2));

    gateway.invoke(header(), Following.RESULT);

    assertFalse(rpcs.invokes().get(1).header().hasTimeout());
  }

  @Test
  void aRequestThatFailsUnwrittenTwiceIsSentTwiceAndNeverThrice() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 2));

    RpcFailed failed = invokeFails(header());

    assertEquals(RpcFailed.Kind.UNWRITTEN, failed.kind());
    assertEquals(RpcCode.UNAVAILABLE, failed.code());
    assertEquals(2, rpcs.invokes().size());
    assertEquals(
        new Interruption.BeforeAccepted(
            new StreamBroken.NeverWritten(RpcCode.UNAVAILABLE, "connection refused")),
        failed.beforeAccepted());
  }

  @Test
  void aSendingTheGatewayAnsweredUnauthenticatedPoisonsTheProofOfEverySendingAfterIt() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 2));

    RpcFailed failed = invokeFails(header());

    assertEquals(RpcFailed.Kind.REFUSED, failed.kind());
    assertEquals(3, rpcs.invokes().size());
    assertEquals(2, source.issued());
  }

  @Test
  void aSendingAnsweredUnauthenticatedAndRenewedThenProvedUnwrittenWithNoTimeLeftIsNotUnwritten() {
    Asking<Conversation> first = ScriptedRpcs.held(1);
    held.add(first);
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1)).willInvoke(first);
    CompletableFuture<RpcFailed> invoking = Background.run(() -> invokeFails(headerWithTimeout(4)));
    rpcs.awaitInvokes(2);
    clock.advance(Duration.ofSeconds(4));

    failFirstInvoke(ScriptedRpcs.NEVER_WRITTEN);

    assertEquals(RpcFailed.Kind.REFUSED, Background.await(invoking).kind());
  }

  @Test
  void aSendingProvedUnwrittenFollowedByOneThatMayHaveBeenWrittenIsRefusedNotUnwritten() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.MAY_BE_WRITTEN, 2));

    RpcFailed failed = invokeFails(header());

    assertEquals(RpcFailed.Kind.REFUSED, failed.kind());
    assertEquals(2, rpcs.invokes().size());
  }

  @Test
  void anUnwrittenSendingSaysNothingOfAnAttachedCallsExecution() {
    RpcFailed failed = RpcFailed.unwritten(ScriptedRpcs.NEVER_WRITTEN);

    assertEquals(
        new Interruption.BeforeAccepted(
            new StreamBroken.Rpc(RpcCode.UNAVAILABLE, "connection refused")),
        failed.onAttach());
  }

  @Test
  void aRequestThatMayHaveBeenWrittenIsNeverSentAgain() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.MAY_BE_WRITTEN, 1)).willInvoke(opened(2));

    RpcFailed failed = invokeFails(header());

    assertEquals(RpcFailed.Kind.REFUSED, failed.kind());
    assertEquals(RpcCode.UNAVAILABLE, failed.code());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aStatusTheGatewayWroteIsNeverSentAgainEvenWhenItSaysUnavailable() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.GATEWAY_UNAVAILABLE, 1)).willInvoke(opened(2));

    RpcFailed failed = invokeFails(header());

    assertEquals("draining", failed.getMessage());
    assertEquals(RpcCode.UNAVAILABLE, failed.code());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void aStatusTheTransportMadeUpIsReportedUnavailableWhateverItsCode() {
    rpcs.willInvoke(
        ScriptedRpcs.failed(new RpcStatus(RpcCode.CANCELLED, "reset", false, false), 1));

    assertEquals(RpcCode.UNAVAILABLE, invokeFails(header()).code());
  }

  @Test
  void aTokenTheGatewayRefusedIsRenewedOnceAndTheRequestSentAgainOnTheSameConnection()
      throws Exception {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1)).willInvoke(opened(1));

    gateway.invoke(header(), Following.RESULT);

    assertEquals(
        List.of("tok-1", "tok-2"),
        rpcs.invokes().stream().map(sent -> sent.token().expose()).toList());
    assertEquals(
        List.of(Link.SHARED, Link.SHARED),
        rpcs.invokes().stream().map(ScriptedRpcs.Invoked::link).toList());
    assertEquals(2, source.issued());
  }

  @Test
  void aTokenTheGatewayRefusesTwiceReachesTheCallerAndNeverLoops() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willInvoke(opened(1));

    RpcFailed failed = invokeFails(header());

    assertEquals(RpcCode.UNAUTHENTICATED, failed.code());
    assertEquals(2, rpcs.invokes().size());
    assertEquals(2, source.issued());
  }

  @Test
  void aSubmissionRenewsItsTokenOnceWhateverTheNumberOfItsSendings() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 2));

    RpcFailed failed = invokeFails(header());

    assertEquals(RpcCode.UNAUTHENTICATED, failed.code());
    assertEquals(3, rpcs.invokes().size());
    assertEquals(2, source.issued());
  }

  @Test
  void aCallerWithNoTokenSendsNothing() {
    source.failWith(TokenException.endpointUnreachable("down"));

    RpcFailed failed = invokeFails(header());

    assertEquals(RpcFailed.Kind.NO_TOKEN, failed.kind());
    assertEquals(List.of(), rpcs.invokes());
  }

  @Test
  void aNodeThatAcceptedTheConnectionAndAnswersNothingIsGivenUpAtTheBoundOfAnAttempt() {
    Asking<Conversation> silent = ScriptedRpcs.held(7);
    held.add(silent);
    rpcs.willInvoke(silent);
    CompletableFuture<RpcFailed> invoking = Background.run(() -> invokeFails(header()));
    rpcs.awaitInvokes(1);
    Background.awaitParked(invoking);
    assertEquals(List.of(), clock.pending(RPC_ATTEMPT));

    silent.connected().complete(null);
    clock.awaitPending(RPC_ATTEMPT, at(10));
    clock.advance(Duration.ofSeconds(9));

    assertFalse(invoking.isDone());
    assertEquals(List.of(at(10)), clock.pending(RPC_ATTEMPT));
    clock.advance(Duration.ofSeconds(1));
    RpcFailed failed = Background.await(invoking);
    assertEquals(RpcFailed.Kind.NO_NODE_ANSWERED, failed.kind());
    assertEquals(List.of(Optional.of(new Generation(7))), rpcs.abandoned());
    assertTrue(silent.answer().isCancelled());
    assertEquals(1, rpcs.invokes().size());
  }

  @Test
  void theBoundOfAnAttemptIsTheTimeoutOfTheCallWhenThatIsShorter() {
    Asking<Conversation> silent = ScriptedRpcs.held(1);
    rpcs.willInvoke(silent);
    CompletableFuture<RpcFailed> invoking = Background.run(() -> invokeFails(headerWithTimeout(3)));
    rpcs.awaitInvokes(1);

    silent.connected().complete(null);

    clock.awaitPending(RPC_ATTEMPT, at(3));
    clock.advance(Duration.ofSeconds(3));
    assertEquals(RpcFailed.Kind.NO_NODE_ANSWERED, Background.await(invoking).kind());
  }

  @Test
  void aNodeThatAnswersBeforeTheBoundEndsTheWaitAndKeepsTheConnection() throws Exception {
    Asking<Conversation> slow = ScriptedRpcs.held(1);
    rpcs.willInvoke(slow);
    CompletableFuture<Conversation> invoking =
        Background.run(() -> {
          try {
            return gateway.invoke(header(), Following.RESULT);
          } catch (RpcFailed failed) {
            throw new AssertionError(failed);
          }
        });
    rpcs.awaitInvokes(1);
    slow.connected().complete(null);
    clock.awaitPending(RPC_ATTEMPT, at(10));

    slow.answer().complete(ScriptedConversation.open().conversation());

    assertNotNull(Background.await(invoking));
    assertEquals(List.of(), clock.pending(RPC_ATTEMPT));
    assertEquals(List.of(), rpcs.abandoned());
  }

  @Test
  void anAttachRenewsARefusedTokenOnceAndTakesTheNodesRefusalAsItIs() throws Exception {
    AttachHeader attach = AttachHeader.newBuilder().setCallId(Frames.CALL).build();
    rpcs.willAttach(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1)).willAttach(opened(1));

    gateway.attach(attach, Following.RESULT);

    assertEquals(
        List.of("tok-1", "tok-2"),
        rpcs.attaches().stream().map(sent -> sent.token().expose()).toList());

    rpcs.willAttach(
        ScriptedRpcs.failed(new RpcStatus(RpcCode.NOT_FOUND, "no such call", true, false), 1));
    RpcFailed refused =
        assertThrows(RpcFailed.class, () -> gateway.attach(attach, Following.RESULT));
    assertEquals(RpcCode.NOT_FOUND, refused.code());
    assertEquals("no such call", refused.getMessage());
  }

  @Test
  void aCancelAnswersWhereTheCallStandsAfterwards() throws Exception {
    rpcs.willCancel(
        ScriptedRpcs.answered(
            CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp("acme.orders.v1.Orders/Create")
                .setState(io.github.naharoo.ostrel.sdk.wire.CallState.RUNNING)
                .setCancelRequested(true)
                .build(),
            1));

    CallSnapshot snapshot =
        gateway.cancel(CancelRequest.newBuilder().setCallId(Frames.CALL).setReason("stop").build());

    assertEquals(CallId.parse(Frames.CALL), snapshot.callId());
    assertEquals(CallState.RUNNING, snapshot.state());
    assertTrue(snapshot.cancelRequested());
  }

  @Test
  void aStatusThatNamesNoReadableCallIsABrokenProtocol() {
    rpcs.willReadStatus(
        ScriptedRpcs.answered(CallStatus.newBuilder().setCallId("nope").build(), 1));

    RpcFailed failed =
        assertThrows(
            RpcFailed.class, () -> gateway.callStatus(GetCallRequest.getDefaultInstance()));

    assertEquals(RpcFailed.Kind.VIOLATED, failed.kind());
    assertEquals(Interruption.Protocol.class, failed.beforeAccepted().getClass());
  }

  @Test
  void aReadNoNodeAnsweredIsAskedAgainOnANewConnectionUpToThreeTimesInAll() {
    Asking<CallStatus> first = ScriptedRpcs.held(1);
    Asking<CallStatus> second = ScriptedRpcs.held(2);
    Asking<CallStatus> third = ScriptedRpcs.held(3);
    rpcs.willReadStatus(first).willReadStatus(second).willReadStatus(third);
    CompletableFuture<RpcFailed> reading =
        Background.run(() ->
            assertThrows(
                RpcFailed.class, () -> gateway.callStatus(GetCallRequest.getDefaultInstance())));

    for (Asking<CallStatus> asking : List.of(first, second, third)) {
      asking.connected().complete(null);
      clock.awaitPending(RPC_ATTEMPT, Moment.afterStart(clock.now().sinceStart().plusSeconds(10)));
      clock.advance(Duration.ofSeconds(10));
    }

    assertEquals(RpcFailed.Kind.NO_NODE_ANSWERED, Background.await(reading).kind());
    assertEquals(3, rpcs.statusReads().size());
    assertEquals(
        List.of(
            Optional.of(new Generation(1)),
            Optional.of(new Generation(2)),
            Optional.of(new Generation(3))),
        rpcs.abandoned());
  }

  @Test
  void anInterruptedWaitIsNotMistakenForAnUnansweredNode() {
    Asking<Conversation> silent = ScriptedRpcs.held(1);
    rpcs.willInvoke(silent);
    CompletableFuture<Throwable> invoking =
        Background.run(() -> {
          Thread.currentThread().interrupt();
          try {
            gateway.invoke(header(), Following.RESULT);
            return null;
          } catch (Throwable thrown) {
            return thrown;
          }
        });

    assertInstanceOf(Time.Interrupted.class, Background.await(invoking));
  }

  // ------------------------------------------------------------------ a streaming invoke

  private RpcFailed streamingFails(CallHeader header) {
    return assertThrows(RpcFailed.class, () -> gateway.invokeStreaming(header));
  }

  @Test
  void aStreamingInvokeIsSentOnceWithTheTokenTheClientHoldsAndAsNoOtherRpcIs() throws Exception {
    rpcs.willInvokeStreaming(opened(1));

    Conversation conversation = gateway.invokeStreaming(header());

    assertEquals(1, conversation.generation().id());
    assertEquals(
        List.of(new ScriptedRpcs.Streamed(header(), new AccessToken("tok-1"))), rpcs.streamings());
    assertEquals(List.of(), rpcs.invokes());
  }

  @Test
  void aStreamingRequestNoByteOfReachedANodeIsNeverSentAgainNorReportedNotExecuted() {
    rpcs.willInvokeStreaming(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvokeStreaming(opened(2));

    RpcFailed failed = streamingFails(header());

    assertEquals(RpcFailed.Kind.REFUSED, failed.kind());
    assertEquals(RpcCode.UNAVAILABLE, failed.code());
    assertEquals(1, rpcs.streamings().size());
  }

  @Test
  void aStreamingInvokeRenewsATokenTheGatewayRefusedOnceAndSendsItAgain() throws Exception {
    rpcs.willInvokeStreaming(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willInvokeStreaming(opened(1));

    gateway.invokeStreaming(header());

    assertEquals(
        List.of("tok-1", "tok-2"),
        rpcs.streamings().stream().map(sent -> sent.token().expose()).toList());
    assertEquals(2, source.issued());
  }

  @Test
  void aStreamingInvokeTheGatewayRefusesTwiceReachesTheCallerAndNeverLoops() {
    rpcs.willInvokeStreaming(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willInvokeStreaming(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willInvokeStreaming(opened(1));

    RpcFailed failed = streamingFails(header());

    assertEquals(RpcCode.UNAUTHENTICATED, failed.code());
    assertEquals(2, rpcs.streamings().size());
  }

  @Test
  void aStreamingInvokeOfACallerWithNoTokenSendsNothing() {
    source.failWith(TokenException.endpointUnreachable("down"));

    RpcFailed failed = streamingFails(header());

    assertEquals(RpcFailed.Kind.NO_TOKEN, failed.kind());
    assertEquals(List.of(), rpcs.streamings());
  }

  @Test
  void aStreamingInvokeNoNodeAnswersIsGivenUpAtTheBoundOfAnAttemptAndNamesIt() {
    Asking<Conversation> silent = ScriptedRpcs.held(7);
    rpcs.willInvokeStreaming(silent);
    CompletableFuture<RpcFailed> invoking = Background.run(() -> streamingFails(header()));
    rpcs.awaitStreamings(1);
    Background.awaitParked(invoking);
    assertEquals(List.of(), clock.pending(RPC_ATTEMPT));

    silent.connected().complete(null);
    clock.awaitPending(RPC_ATTEMPT, at(10));
    clock.advance(Duration.ofSeconds(9));

    assertFalse(invoking.isDone());
    clock.advance(Duration.ofSeconds(1));
    RpcFailed failed = Background.await(invoking);
    assertEquals(RpcFailed.Kind.NO_NODE_ANSWERED, failed.kind());
    assertEquals("no node answered within the bound of an attempt", failed.getMessage());
    assertEquals(List.of(Optional.of(new Generation(7))), rpcs.abandoned());
    assertTrue(silent.answer().isCancelled());
    assertEquals(1, rpcs.streamings().size());
  }

  @Test
  void theBoundOfAStreamingInvokeIsTheTimeoutOfTheCallWhenThatIsShorter() {
    Asking<Conversation> silent = ScriptedRpcs.held(1);
    rpcs.willInvokeStreaming(silent);
    CompletableFuture<RpcFailed> invoking =
        Background.run(() -> streamingFails(headerWithTimeout(3)));
    rpcs.awaitStreamings(1);

    silent.connected().complete(null);

    clock.awaitPending(RPC_ATTEMPT, at(3));
    clock.advance(Duration.ofSeconds(3));
    assertEquals(RpcFailed.Kind.NO_NODE_ANSWERED, Background.await(invoking).kind());
  }
}
