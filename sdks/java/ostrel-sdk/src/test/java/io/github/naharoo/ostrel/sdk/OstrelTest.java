package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.StringValue;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.time.Instant;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.Test;

class OstrelTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final String ID = "t.Svc/Echo";

  private final ManualTime clock = ManualTime.startingAt(WALL);
  private final ScriptedRpcs rpcs = new ScriptedRpcs();
  private final AtomicInteger closed = new AtomicInteger();
  private final Ostrel ostrel =
      new Ostrel(
          new Calls(
              new Gateway(
                  rpcs,
                  NumberedTokens.over(new NumberedTokens(), clock),
                  Backoff.drawnBy(window -> window),
                  clock.time(),
                  Bounds.defaults())),
          closed::incrementAndGet);

  private static Op<StringValue, StringValue, Oops> echo() {
    return Op.unary(
        ID,
        "sha256:h",
        "google.protobuf.StringValue",
        StringValue.parser(),
        StringValue.parser(),
        Oops::decode);
  }

  private static String text(String value) {
    return new String(StringValue.of(value).toByteArray(), StandardCharsets.UTF_8);
  }

  private static Asking<Conversation> answering(
      io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame last) {
    return ScriptedRpcs.answered(
        ScriptedConversation.open().push(Frames.accepted(), last).conversation(new Generation(1)),
        1);
  }

  private static Asking<Conversation> accepting() {
    return ScriptedRpcs.answered(
        ScriptedConversation.open().push(Frames.accepted()).conversation(new Generation(1)), 1);
  }

  @Test
  void aCallReturnsTheResponseTheResponderSent() {
    rpcs.willInvoke(answering(Frames.ok(text("pong"))));

    StringValue response = ostrel.call(echo(), StringValue.of("ping"), CallOptions.none());

    assertEquals("pong", response.getValue());
    assertEquals(1, rpcs.invokes().size());
    assertEquals(ID, rpcs.invokes().get(0).header().getOp());
  }

  @Test
  void aResponseThatDoesNotDecodeIsAnInvalidResponseOfACallThatRan() {
    rpcs.willInvoke(answering(Frames.ok("\u0007")));

    CallException failed =
        assertThrows(
            CallException.class,
            () -> ostrel.call(echo(), StringValue.of("p"), CallOptions.none()));

    assertEquals(OutcomeCode.INTERNAL, failed.code());
    assertEquals(Executed.YES, failed.executed());
    assertEquals("INVALID_RESPONSE", failed.detailCode());
    assertInstanceOf(
        Interruption.UnreadableResponse.class, failed.failure().interruption().orElseThrow());
    assertEquals(Optional.of(CallId.parse(Frames.CALL)), failed.callId());
    assertEquals(Optional.empty(), failed.declared(Oops::decode));
  }

  @Test
  void anErrorTheOpDeclaresReachesTheCallerDecoded() {
    rpcs.willInvoke(answering(Frames.appError(Oops.TYPE, text("broken"))));

    CallException failed =
        assertThrows(
            CallException.class,
            () -> ostrel.call(echo(), StringValue.of("p"), CallOptions.none()));

    assertEquals(OutcomeCode.APP_ERROR, failed.code());
    assertEquals(Executed.YES, failed.executed());
    assertEquals(Optional.of(new Oops("broken")), failed.declared(Oops::decode));
    assertEquals(Optional.of(CallId.parse(Frames.CALL)), failed.callId());
    assertEquals("declared", failed.detail());
    assertTrue(failed.getMessage().contains("declared"), failed.getMessage());
  }

  @Test
  void anErrorTheOpDoesNotDeclareIsAnUndeclaredErrorOfACallThatRan() {
    rpcs.willInvoke(answering(Frames.appError("test.Other", text("x"))));

    CallException failed =
        assertThrows(
            CallException.class,
            () -> ostrel.call(echo(), StringValue.of("p"), CallOptions.none()));

    assertEquals(OutcomeCode.RESPONDER_FAILED, failed.code());
    assertEquals("UNDECLARED_ERROR", failed.detailCode());
    assertEquals(Executed.YES, failed.executed());
    assertEquals(
        Optional.of(new Interruption.UndeclaredError("test.Other", Executed.YES)),
        failed.failure().interruption());
    assertEquals(Optional.empty(), failed.declared(Oops::decode));
  }

  @Test
  void aDeclaredErrorThatDoesNotDecodeIsAnInvalidResponse() {
    rpcs.willInvoke(answering(Frames.appError(Oops.TYPE, "\u0007")));

    CallException failed =
        assertThrows(
            CallException.class,
            () -> ostrel.call(echo(), StringValue.of("p"), CallOptions.none()));

    assertEquals(OutcomeCode.INTERNAL, failed.code());
    assertEquals("INVALID_RESPONSE", failed.detailCode());
    Interruption.UnreadableResponse unreadable =
        assertInstanceOf(
            Interruption.UnreadableResponse.class, failed.failure().interruption().orElseThrow());
    assertTrue(
        unreadable.reason().startsWith("the error `test.Oops` does not decode: "),
        unreadable.reason());
  }

  @Test
  void anOutcomeOstrelDecidedReachesTheCallerWithItsCodeAndExecution() {
    rpcs.willInvoke(
        answering(
            Frames.failed(
                io.github.naharoo.ostrel.sdk.wire.OutcomeCode.THROTTLED,
                io.github.naharoo.ostrel.sdk.wire.Executed.NO)));

    CallException failed =
        assertThrows(
            CallException.class,
            () -> ostrel.call(echo(), StringValue.of("p"), CallOptions.none()));

    assertEquals(OutcomeCode.THROTTLED, failed.code());
    assertEquals(Executed.NO, failed.executed());
    assertEquals(1, failed.attempts());
    assertEquals(Optional.empty(), failed.failure().interruption());
  }

  @Test
  void aCallThatNeverGotAnIdSaysSo() {
    rpcs.willInvoke(
        ScriptedRpcs.answered(
            ScriptedConversation.open()
                .end(new RpcStatus(RpcCode.OK, "", true, false))
                .conversation(new Generation(1)),
            1));

    CallException failed =
        assertThrows(
            CallException.class,
            () -> ostrel.call(echo(), StringValue.of("p"), CallOptions.none()));

    assertEquals(Optional.empty(), failed.callId());
    assertEquals(OutcomeCode.UNAVAILABLE, failed.code());
    assertEquals(Executed.UNKNOWN, failed.executed());
  }

  @Test
  void aRefusedOptionIsAnErrorBeforeAnythingIsSent() {
    CallException failed =
        assertThrows(
            CallException.class,
            () ->
                ostrel.call(
                    echo(), StringValue.of("p"), CallOptions.builder().targetGroup("eu").build()));

    assertEquals(OutcomeCode.REJECTED, failed.code());
    assertEquals(RejectReason.INVALID_ARGUMENT, failed.rejectReason());
    assertEquals(Executed.NO, failed.executed());
    assertEquals(List.of(), rpcs.invokes());
  }

  @Test
  void aCallAsyncCompletesWithTheResponseOrFailsWithTheCallException() throws Exception {
    rpcs.willInvoke(answering(Frames.ok(text("pong"))))
        .willInvoke(
            answering(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OVERLOADED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.NO)));

    CompletableFuture<StringValue> ok =
        ostrel.callAsync(echo(), StringValue.of("a"), CallOptions.none());
    assertEquals("pong", ok.get().getValue());
    CompletableFuture<StringValue> bad =
        ostrel.callAsync(echo(), StringValue.of("b"), CallOptions.none());
    ExecutionException failed = assertThrows(ExecutionException.class, bad::get);

    assertEquals(
        OutcomeCode.OVERLOADED, assertInstanceOf(CallException.class, failed.getCause()).code());
  }

  @Test
  void theProgressOfACallGoesToTheObserverTheCallerGave() {
    rpcs.willInvoke(
        ScriptedRpcs.answered(
            ScriptedConversation.open()
                .push(Frames.accepted(), Frames.progress(40, "packing"), Frames.ok(text("pong")))
                .conversation(new Generation(1)),
            1));
    List<ProgressReport> seen = new ArrayList<>();

    ostrel.call(echo(), StringValue.of("p"), CallOptions.builder().onProgress(seen::add).build());

    assertEquals(List.of(new ProgressReport(Optional.of(40), "packing", Optional.empty())), seen);
  }

  @Test
  void aStartedCallHasItsIdAndItsResult() throws Exception {
    rpcs.willInvoke(answering(Frames.ok(text("pong"))));

    CallHandle<StringValue> handle = ostrel.start(echo(), StringValue.of("p"), CallOptions.none());

    assertEquals(CallId.parse(Frames.CALL), handle.callId());
    assertEquals("pong", handle.resultAsync().get().getValue());
  }

  @Test
  void aStartedCallThatEndedBeforeItCouldBeFollowedThrowsWhenItsResultIsRead() {
    rpcs.willInvoke(
        answering(
            Frames.failed(
                io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OVERLOADED,
                io.github.naharoo.ostrel.sdk.wire.Executed.NO)));
    CallHandle<StringValue> handle = ostrel.start(echo(), StringValue.of("p"), CallOptions.none());

    CallException failed = assertThrows(CallException.class, handle::result);

    assertEquals(OutcomeCode.OVERLOADED, failed.code());
  }

  @Test
  void aCallThatCannotBeStartedThrowsFromStartWithoutAnId() {
    CallException failed =
        assertThrows(
            CallException.class,
            () ->
                ostrel.start(
                    echo(),
                    StringValue.of("p"),
                    CallOptions.builder().idempotencyKey("k").build()));

    assertEquals(RejectReason.INVALID_ARGUMENT, failed.rejectReason());
    assertEquals(Optional.empty(), failed.callId());
  }

  @Test
  void aCancelNamesTheCallAndTheReasonAndAnswersWhereTheCallStands() {
    rpcs.willInvoke(accepting())
        .willCancel(
            ScriptedRpcs.answered(
                CallStatus.newBuilder()
                    .setCallId(Frames.CALL)
                    .setOp(ID)
                    .setState(io.github.naharoo.ostrel.sdk.wire.CallState.RUNNING)
                    .setCancelRequested(true)
                    .build(),
                1));
    CallHandle<StringValue> handle = ostrel.start(echo(), StringValue.of("p"), CallOptions.none());

    CallSnapshot snapshot = handle.cancel("changed my mind");

    assertTrue(snapshot.cancelRequested());
    assertEquals("changed my mind", rpcs.cancels().get(0).getReason());
    assertEquals(Frames.CALL, rpcs.cancels().get(0).getCallId());
  }

  @Test
  void aCancelReasonLongerThanTheGatewayKeepsIsRefusedBeforeAnythingIsSent() {
    rpcs.willInvoke(accepting());
    CallHandle<StringValue> handle = ostrel.start(echo(), StringValue.of("p"), CallOptions.none());

    IllegalArgumentException refused =
        assertThrows(IllegalArgumentException.class, () -> handle.cancel("x".repeat(257)));

    assertEquals("a cancel reason has 257 characters, more than 256", refused.getMessage());
    assertEquals(List.of(), rpcs.cancels());
  }

  @Test
  void aCancelTheGatewayRefusesIsACallExceptionOfAnUnknownExecution() {
    rpcs.willInvoke(accepting())
        .willCancel(
            ScriptedRpcs.failed(
                new RpcStatus(RpcCode.PERMISSION_DENIED, "not yours", true, false), 1));
    CallHandle<StringValue> handle = ostrel.start(echo(), StringValue.of("p"), CallOptions.none());

    CallException failed = assertThrows(CallException.class, () -> handle.cancel("r"));

    assertEquals(OutcomeCode.UNAVAILABLE, failed.code());
    assertEquals(Executed.UNKNOWN, failed.executed());
  }

  @Test
  void aCallThatNeverReachedANodeSaysItDidNotRunAndAnIdleCancelSaysNothingOfIt() {
    rpcs.willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 1))
        .willInvoke(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 2))
        .willCancel(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 3))
        .willCancel(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 4))
        .willCancel(ScriptedRpcs.failed(ScriptedRpcs.NEVER_WRITTEN, 5));

    CallException call =
        assertThrows(
            CallException.class,
            () -> ostrel.call(echo(), StringValue.of("p"), CallOptions.none()));
    CallException cancel =
        assertThrows(CallException.class, () -> ostrel.cancel(CallId.parse(Frames.CALL), "r"));

    assertEquals(Executed.NO, call.executed());
    assertEquals(Executed.UNKNOWN, cancel.executed());
  }

  @Test
  void anAttachmentFollowsACallByItsIdAndNamesTheOpItExpects() {
    rpcs.willAttach(answering(Frames.ok(text("late"))));

    Attachment<StringValue> attachment = ostrel.attach(echo(), CallId.parse(Frames.CALL));

    assertEquals("late", attachment.result().getValue());
    assertEquals(Frames.CALL, rpcs.attaches().get(0).header().getCallId());
    assertEquals(ID, rpcs.attaches().get(0).header().getExpectedOp());
    assertFalse(rpcs.attaches().get(0).header().hasTimeout());
  }

  @Test
  void anAttachmentToACallOfAnotherOpIsTheGatewaysAnswer() {
    rpcs.willAttach(
        answering(
            Frames.failed(
                io.github.naharoo.ostrel.sdk.wire.OutcomeCode.REJECTED,
                io.github.naharoo.ostrel.sdk.wire.Executed.NO)));

    CallException failed =
        assertThrows(
            CallException.class, () -> ostrel.attach(echo(), CallId.parse(Frames.CALL)).result());

    assertEquals(OutcomeCode.REJECTED, failed.code());
  }

  @Test
  void aCallIsCancelledByItsKeyForTheOpThatKeysIt() {
    rpcs.willCancel(
        ScriptedRpcs.answered(
            CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp(ID)
                .setState(io.github.naharoo.ostrel.sdk.wire.CallState.RUNNING)
                .build(),
            1));

    ostrel.cancelByKey(echo(), "order-7", "dup");

    assertEquals(ID, rpcs.cancels().get(0).getKey().getOp());
    assertEquals("order-7", rpcs.cancels().get(0).getKey().getIdempotencyKey());
    assertEquals("dup", rpcs.cancels().get(0).getReason());
  }

  @Test
  void aCallsStatusIsReadWithoutWaitingOnIt() {
    rpcs.willReadStatus(
        ScriptedRpcs.answered(
            CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp(ID)
                .setState(io.github.naharoo.ostrel.sdk.wire.CallState.RUNNING)
                .build(),
            1));

    CallSnapshot snapshot = ostrel.status(CallId.parse(Frames.CALL));

    assertEquals(CallState.RUNNING, snapshot.state());
    assertEquals(Frames.CALL, rpcs.statusReads().get(0).getCallId());
    assertFalse(rpcs.statusReads().get(0).getIncludeResult());
  }

  @Test
  void closingTheClientClosesWhatItHoldsOnce() {
    ostrel.close();
    ostrel.close();

    assertEquals(1, closed.get());
  }

  @Test
  void aTimeoutTheCallerGaveIsHonouredByTheGatewayPath() {
    rpcs.willInvoke(answering(Frames.ok(text("pong"))));

    ostrel.call(
        echo(), StringValue.of("p"), CallOptions.builder().timeout(Duration.ofSeconds(7)).build());

    assertEquals(
        Frames.duration(Duration.ofSeconds(7)), rpcs.invokes().get(0).header().getTimeout());
  }
}
