package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.Result;
import org.junit.jupiter.api.Test;

class ReportedTest {
  private static final AttemptKey ATTEMPT = new AttemptKey(Invoking.CALL, "g1", 2);

  private static Result wire(Handled handled) {
    return Reported.of(handled).toWire(ATTEMPT);
  }

  @Test
  void aResponseIsTheResultOfTheAttemptItAnswers() {
    Result result = wire(new Handled.Response(ByteString.copyFromUtf8("ok")));
    assertEquals(ATTEMPT.toWire(), result.getRef());
    assertEquals(Result.ResultCase.PAYLOAD, result.getResultCase());
    assertEquals("ok", result.getPayload().toStringUtf8());
  }

  @Test
  void anEmptyResponseIsStillAPayloadNotNoResult() {
    assertEquals(
        Result.ResultCase.PAYLOAD, wire(new Handled.Response(ByteString.EMPTY)).getResultCase());
  }

  @Test
  void aDeclaredErrorKeepsItsTypePayloadRetryableFlagAndMessage() {
    Result result =
        wire(new Handled.Declared("test.Oops", ByteString.copyFromUtf8("p"), true, "busy"));
    assertEquals(Result.ResultCase.APP_ERROR, result.getResultCase());
    assertEquals("test.Oops", result.getAppError().getType());
    assertEquals("p", result.getAppError().getPayload().toStringUtf8());
    assertEquals(true, result.getAppError().getRetryable());
    assertEquals("busy", result.getAppError().getMessage());
    Result plain = wire(new Handled.Declared("test.Oops", ByteString.EMPTY, false, ""));
    assertEquals(false, plain.getAppError().getRetryable());
    assertEquals("", plain.getAppError().getMessage());
  }

  @Test
  void aHandlerThatStoppedBecauseItWasCancelledIsACancelAcknowledgement() {
    assertEquals(Result.ResultCase.CANCELLED, wire(new Handled.Stopped()).getResultCase());
  }

  @Test
  void anErrorTheOpDoesNotDeclareIsToldAsTheFixedTextNeverTheHandlersOwn() {
    Result result = wire(new Handled.Undeclared("the secret the handler knew"));
    assertEquals(Result.ResultCase.FAILURE, result.getResultCase());
    assertEquals(
        "the handler failed with an error the op does not declare",
        result.getFailure().getDetail());
    assertEquals("UNDECLARED_ERROR", result.getFailure().getDetailCode());
  }

  @Test
  void everyFailureHasItsOwnFixedTextAndDetailCode() {
    assertEquals("the handler panicked", Failed.PANICKED.detail());
    assertEquals("", Failed.PANICKED.detailCode());
    assertEquals(
        "the responder stopped before the handler finished", Failed.DRAIN_TIMEOUT.detail());
    assertEquals("DRAIN_TIMEOUT", Failed.DRAIN_TIMEOUT.detailCode());
    assertEquals("the responder serves no handler for the op", Failed.NO_HANDLER.detail());
    assertEquals("the responder cannot read the invocation", Failed.UNREADABLE_INVOCATION.detail());
    assertEquals(
        "the responder holds no registration of the invocation",
        Failed.UNKNOWN_REGISTRATION.detail());
    assertEquals(
        "the handler of the op serves another exchange pattern than the invocation",
        Failed.WRONG_PATTERN.detail());
    for (Failed failed : Failed.values()) {
      Result result = new Reported.Failure(failed).toWire(ATTEMPT);
      assertEquals(failed.detail(), result.getFailure().getDetail());
      assertEquals(failed.detailCode(), result.getFailure().getDetailCode());
    }
    assertEquals("", Failed.NO_HANDLER.detailCode());
    assertEquals("", Failed.UNREADABLE_INVOCATION.detailCode());
    assertEquals("", Failed.UNKNOWN_REGISTRATION.detailCode());
    assertEquals("", Failed.WRONG_PATTERN.detailCode());
  }
}
