package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.AppError;
import io.github.naharoo.ostrel.sdk.wire.Final;
import io.github.naharoo.ostrel.sdk.wire.Outcome;
import io.github.naharoo.ostrel.sdk.wire.QuotaLimit;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class CompletionTest {
  private static Outcome.Builder outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode code) {
    return Outcome.newBuilder()
        .setCode(code)
        .setExecuted(io.github.naharoo.ostrel.sdk.wire.Executed.UNKNOWN)
        .setAttempts(1);
  }

  private static Final ended(Outcome.Builder outcome, String payload) {
    return Final.newBuilder()
        .setOutcome(outcome)
        .setPayload(ByteString.copyFromUtf8(payload))
        .build();
  }

  private static Failure failure(Final frame) {
    return assertInstanceOf(Completion.Failed.class, Completion.ofFinal(frame)).failure();
  }

  @Test
  void aFinalFrameOfAnOkCallIsItsResponse() {
    Completion completion =
        Completion.ofFinal(
            ended(
                outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OK)
                    .setExecuted(io.github.naharoo.ostrel.sdk.wire.Executed.YES),
                "the response"));
    assertArrayEquals(
        "the response".getBytes(java.nio.charset.StandardCharsets.UTF_8),
        assertInstanceOf(Completion.Response.class, completion).payload());
  }

  @Test
  void aFinalFrameOfAnAppErrorIsTheErrorTheOpDeclaresWithTheExecutionOfItsOutcome() {
    Outcome.Builder app =
        outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.APP_ERROR)
            .setExecuted(io.github.naharoo.ostrel.sdk.wire.Executed.NO)
            .setAppError(
                AppError.newBuilder()
                    .setType("acme.orders.v1.InsufficientStock")
                    .setPayload(ByteString.copyFromUtf8("the error"))
                    .setRetryable(true)
                    .setMessage("only 2 left"));
    DeclaredError declared =
        assertInstanceOf(Completion.Declared.class, Completion.ofFinal(ended(app, ""))).error();
    assertEquals("acme.orders.v1.InsufficientStock", declared.typeName());
    assertArrayEquals(
        "the error".getBytes(java.nio.charset.StandardCharsets.UTF_8), declared.payload());
    assertTrue(declared.retryable());
    assertEquals("only 2 left", declared.message());
    assertEquals(Executed.NO, declared.executed());
  }

  @Test
  void anAppErrorWithNoErrorIsABrokenProtocol() {
    Failure failure =
        failure(ended(outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.APP_ERROR), ""));
    assertEquals(OutcomeCode.INTERNAL, failure.code());
    assertEquals(Executed.UNKNOWN, failure.executed());
    assertEquals(
        "the gateway broke the call protocol: its final frame reports an error the op declares and no error",
        failure.detail());
  }

  @Test
  void aFinalFrameWithoutAnOutcomeIsABrokenProtocol() {
    Failure failure = failure(Final.getDefaultInstance());
    assertEquals(OutcomeCode.INTERNAL, failure.code());
    assertEquals(
        "the gateway broke the call protocol: its final frame carries no outcome",
        failure.detail());
  }

  @Test
  void anOutcomeThisSdkCannotReadIsABrokenProtocol() {
    for (Outcome.Builder unreadable :
        List.of(Outcome.newBuilder(), Outcome.newBuilder().setCodeValue(4242))) {
      Failure failure = failure(Final.newBuilder().setOutcome(unreadable).build());
      assertEquals(OutcomeCode.INTERNAL, failure.code());
      assertEquals(
          "the gateway broke the call protocol: its final frame reports an outcome this sdk cannot read",
          failure.detail());
    }
  }

  @Test
  void everyOutcomeThatIsNeitherAResponseNorADeclaredErrorIsAFailureWithEveryFieldOfItsOutcome() {
    for (OutcomeCode code : OutcomeCode.values()) {
      if (code == OutcomeCode.OK || code == OutcomeCode.APP_ERROR) {
        continue;
      }
      Outcome.Builder builder =
          outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.valueOf(code.name()))
              .setExecuted(io.github.naharoo.ostrel.sdk.wire.Executed.NO)
              .setRejectReason(io.github.naharoo.ostrel.sdk.wire.RejectReason.PERMISSION_DENIED)
              .setDetail("because")
              .setDetailCode("BECAUSE")
              .setAttempts(3)
              .setCallId("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f")
              .setRetryAfter(com.google.protobuf.Duration.newBuilder().setSeconds(2).setNanos(500));
      Failure failure = failure(ended(builder, ""));
      assertEquals(code, failure.code());
      assertEquals(Executed.NO, failure.executed());
      assertEquals(RejectReason.PERMISSION_DENIED, failure.rejectReason());
      assertEquals("because", failure.detail());
      assertEquals("BECAUSE", failure.detailCode());
      assertEquals(3, failure.attempts());
      assertEquals(Optional.of(Duration.ofSeconds(2, 500)), failure.retryAfter());
      assertEquals(
          Optional.of(CallId.parse("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f")), failure.callId());
      assertEquals(Optional.empty(), failure.interruption());
    }
  }

  @Test
  void aWaitThatIsNegativeIsNoWaitAndAnOutcomeCallIdThatIsNoCallIdIsNone() {
    Failure failure =
        failure(
            ended(
                outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.THROTTLED)
                    .setRetryAfter(com.google.protobuf.Duration.newBuilder().setSeconds(-1))
                    .setCallId("nonsense"),
                ""));
    assertEquals(Optional.empty(), failure.retryAfter());
    assertEquals(Optional.empty(), failure.callId());
  }

  @Test
  void aThrottledCallReportsTheQuotaThatThrottledIt() {
    Failure failure =
        failure(
            ended(
                outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.THROTTLED)
                    .setQuotaLimit(
                        QuotaLimit.newBuilder()
                            .setQuota("orders-per-minute")
                            .setLimit(60)
                            .setWindow(com.google.protobuf.Duration.newBuilder().setSeconds(60))),
                ""));
    assertEquals(
        Optional.of(new Failure.Quota("orders-per-minute", 60, Duration.ofSeconds(60))),
        failure.quota());
  }

  @Test
  void aFailureTheGatewayDecidedPrintsItsCodeExecutionAndDetail() {
    Failure failure =
        failure(
            ended(
                outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OVERLOADED)
                    .setDetail("too busy"),
                ""));
    assertEquals("the call ended OVERLOADED, executed UNKNOWN: too busy", failure.message());
    Failure bare =
        failure(ended(outcome(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OVERLOADED), ""));
    assertEquals("the call ended OVERLOADED, executed UNKNOWN", bare.message());
  }
}
