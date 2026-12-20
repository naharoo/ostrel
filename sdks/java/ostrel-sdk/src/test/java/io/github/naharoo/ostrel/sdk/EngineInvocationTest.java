package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.ExchangePattern;
import io.github.naharoo.ostrel.sdk.wire.Result;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineInvocationTest extends CallingTest {
  @Test
  void
      anInvocationUsesACreditRunsItsHandlerAndItsResultIsWrittenAndItsCreditComesBackWhenTheNodeAcceptsIt() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    assertEquals(List.of(2), grants(fixture));
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "hello")));
    fixture.link.awaitSent(3);
    Result result = results(fixture).get(0);
    assertEquals(EngineFixture.ref(CALL, 1).getCallId(), result.getRef().getCallId());
    assertEquals(Result.ResultCase.PAYLOAD, result.getResultCase());
    assertEquals("hello", result.getPayload().toStringUtf8());
    assertEquals("started:hello", behaviours.report());
    assertEquals(List.of(new AttemptKey(CALL, "", 1)), fixture.attempts.inFlight());
    assertEquals(
        List.of(2), grants(fixture), "the credit is not given back before the node accepts");
    fixture.serverSends(Invoking.ack(CALL, 1, true, false));
    assertEquals(List.of(2, 1), grants(fixture));
    assertTrue(fixture.attempts.isEmpty());
    end(fixture, ended);
  }

  @Test
  void aResultTheNodeRefusesForGoodIsDroppedAndItsCreditIsGrantedAgain() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "x")));
    fixture.link.awaitSent(3);
    fixture.serverSends(Invoking.ack(CALL, 1, false, false));
    assertTrue(fixture.attempts.isEmpty());
    assertEquals(List.of(2, 1), grants(fixture));
    end(fixture, ended);
  }

  @Test
  void anAckOfAResultTheResponderHoldsNoneOfChangesNothing() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    int before = fixture.sent().size();
    fixture.serverSends(Invoking.ack(CALL, 7, true, false));
    assertEquals(before, fixture.sent().size());
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    fixture.serverSends(Invoking.ack(CALL, 1, true, false));
    assertFalse(fixture.attempts.isEmpty(), "a result that was never written is not acknowledged");
    behaviours.release("g");
    end(fixture, ended);
  }

  @Test
  void anInvocationThatNamesARegistrationTheResponderDoesNotHoldFailsThatAttemptOnly() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(invoke(CALL, 1, "x").setRegId("r_01950000-0000-7000-8000-000000000099")));
    fixture.link.awaitSent(3);
    Result result = results(fixture).get(0);
    assertEquals(
        "the responder holds no registration of the invocation", result.getFailure().getDetail());
    assertTrue(behaviours.quiet(), "no handler ran");
    fixture.serverSends(Invoking.ack(CALL, 1, true, false));
    assertEquals(List.of(2), grants(fixture), "no credit was used, so none is granted back");
    end(fixture, ended);
  }

  @Test
  void anInvocationOfAnOpTheRegistrationServesNoHandlerForIsReportedFailed() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "x").setOp("a.v1.S/Other")));
    fixture.link.awaitSent(3);
    assertEquals(
        "the responder serves no handler for the op",
        results(fixture).get(0).getFailure().getDetail());
    end(fixture, ended);
  }

  @Test
  void anInvocationOfAStreamOnAUnaryHandlerIsReportedFailedForItsPattern() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(invoke(CALL, 1, "x").setExchangePattern(ExchangePattern.CHANNEL)));
    fixture.link.awaitSent(3);
    assertEquals(
        "the handler of the op serves another exchange pattern than the invocation",
        results(fixture).get(0).getFailure().getDetail());
    assertTrue(behaviours.quiet());
    end(fixture, ended);
  }

  @Test
  void anInvocationOfAnAttemptTheResponderHoldsIsIgnoredWhileTheFirstStillRuns() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:h")));
    assertEquals(List.of(new AttemptKey(CALL, "", 1)), fixture.attempts.inFlight());
    assertEquals(
        List.of(2, 1), grants(fixture), "the credit the second delivery used is granted again");
    behaviours.release("g");
    fixture.link.awaitSent(4);
    assertEquals(1, results(fixture).size());
    assertEquals("released:g", results(fixture).get(0).getPayload().toStringUtf8());
    assertTrue(behaviours.quiet(), "the second invocation started no handler");
    end(fixture, ended);
  }

  @Test
  void anInvocationTheNodeSendsWithoutACreditEndsTheResponderWithAViolation() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    fixture.serverSends(Invoking.frame(invoke(CALL, 2, "gate:g")));
    fixture.serverSends(Invoking.frame(invoke(CALL, 3, "gate:g")));
    Ended result = Background.await(ended);
    ServeException failed = assertInstanceOf(Ended.Failed.class, result).error();
    assertEquals(SessionViolation.Kind.CREDITS, ((SessionViolation) failed.getCause()).kind());
    behaviours.release("g");
  }

  @Test
  void anUnreadableInvocationThatNamesItsAttemptIsReportedFailedAndOneThatNamesNoneIsDropped() {
    EngineFixture fixture = fixture(3);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "x").clearDeadline()));
    fixture.link.awaitSent(3);
    assertEquals(
        "the responder cannot read the invocation",
        results(fixture).get(0).getFailure().getDetail());
    int before = fixture.sent().size();
    fixture.serverSends(Invoking.frame(invoke(CALL, 2, "x").clearRef()));
    fixture.link.awaitSent(before + 1);
    assertEquals(
        List.of(3, 1), grants(fixture), "the dropped invocation's credit is granted again");
    assertEquals(1, results(fixture).size(), "and no result is written for it");
    before = fixture.sent().size();
    fixture.serverSends(
        Invoking.frame(
            invoke(CALL, 3, "x")
                .clearDeadline()
                .setRegId("r_01950000-0000-7000-8000-000000000099")));
    fixture.link.awaitSent(before + 1);
    assertEquals(
        "the responder holds no registration of the invocation",
        results(fixture).get(1).getFailure().getDetail());
    end(fixture, ended);
  }

  @Test
  void whatAHandlerEndsWithIsReportedAsTheKindItEndedAndNeverAsWhatItSaid() {
    EngineFixture fixture = fixture(8);
    CompletableFuture<Ended> ended = session(fixture);
    String[] calls = {
      "c_01950000-0000-7000-8000-00000000000a",
      "c_01950000-0000-7000-8000-00000000000b",
      "c_01950000-0000-7000-8000-00000000000c",
      "c_01950000-0000-7000-8000-00000000000d"
    };
    String[] texts = {"fail", "panic", "app_error:Oops:payload", "cancelled_now"};
    for (int index = 0; index < texts.length; index++) {
      fixture.serverSends(Invoking.frame(invoke(calls[index], 1, texts[index])));
      fixture.link.awaitSent(3 + index);
    }
    Result undeclared = resultOf(fixture, calls[0]);
    assertEquals(
        "the handler failed with an error the op does not declare",
        undeclared.getFailure().getDetail());
    assertEquals("UNDECLARED_ERROR", undeclared.getFailure().getDetailCode());
    Result panic = resultOf(fixture, calls[1]);
    assertEquals("the handler panicked", panic.getFailure().getDetail());
    assertEquals("", panic.getFailure().getDetailCode());
    Result declared = resultOf(fixture, calls[2]);
    assertEquals(Oops.TYPE, declared.getAppError().getType());
    assertTrue(declared.getAppError().getRetryable());
    assertEquals(
        ByteString.copyFrom(new Oops("payload").payload()), declared.getAppError().getPayload());
    assertEquals(Result.ResultCase.CANCELLED, resultOf(fixture, calls[3]).getResultCase());
    end(fixture, ended);
  }
}
