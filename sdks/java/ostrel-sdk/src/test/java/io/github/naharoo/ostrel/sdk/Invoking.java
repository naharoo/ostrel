package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.ExchangePattern;
import io.github.naharoo.ostrel.sdk.wire.Identity;
import io.github.naharoo.ostrel.sdk.wire.Invocation;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.time.Instant;

/** Invocations as a node writes them. */
final class Invoking {
  static final String CALL = "c_01950000-0000-7000-8000-000000000001";
  static final String OP = "acme.orders.v1.Orders/Create";
  static final Instant DEADLINE = Instant.parse("2030-01-01T00:00:30Z");

  private Invoking() {}

  /** An invocation of a unary op that is readable in every part. */
  static Invocation.Builder unary(String call, int attempt, String text) {
    return Invocation.newBuilder()
        .setRef(EngineFixture.ref(call, attempt))
        .setOp(OP)
        .setRegId(RegistrationsTest.ONE.value())
        .setExchangePattern(ExchangePattern.REQUEST_RESPONSE)
        .setDeadline(Frames.timestamp(DEADLINE))
        .setTimeLeft(Frames.duration(Duration.ofSeconds(30)))
        .setAttempt(attempt)
        .setPayload(ByteString.copyFromUtf8(text))
        .setClient(Identity.newBuilder().setId("billing"));
  }

  static Invocation.Builder unary(int attempt, String text) {
    return unary(CALL, attempt, text);
  }

  static SessionServerFrame ack(String call, int attempt, boolean accepted, boolean retry) {
    return SessionServerFrame.newBuilder()
        .setResultAck(
            io.github.naharoo.ostrel.sdk.wire.ResultAck.newBuilder()
                .setRef(EngineFixture.ref(call, attempt))
                .setAccepted(accepted)
                .setRetry(retry))
        .build();
  }

  static SessionServerFrame cancel(String call, int attempt, String reason) {
    return SessionServerFrame.newBuilder()
        .setCancel(
            io.github.naharoo.ostrel.sdk.wire.CancelInvocation.newBuilder()
                .setRef(EngineFixture.ref(call, attempt))
                .setReason(reason))
        .build();
  }

  static SessionServerFrame attemptIs(
      String call,
      int attempt,
      io.github.naharoo.ostrel.sdk.wire.AttemptState.State state,
      String why) {
    return SessionServerFrame.newBuilder()
        .setHeartbeatAck(
            io.github.naharoo.ostrel.sdk.wire.HeartbeatAck.newBuilder()
                .addAttempts(
                    io.github.naharoo.ostrel.sdk.wire.AttemptState.newBuilder()
                        .setRef(EngineFixture.ref(call, attempt))
                        .setState(state)
                        .setCancelReason(why)))
        .build();
  }

  static Invocation.Builder stream(
      String call,
      int attempt,
      String op,
      ExchangePattern pattern,
      ByteString payload,
      int credits) {
    Invocation.Builder invocation = unary(call, attempt, "").clearPayload();
    if (!payload.isEmpty()) {
      invocation.setPayload(payload);
    }
    return invocation
        .setOp(op)
        .setExchangePattern(pattern)
        .setInitialCredits(credits)
        .setInitialCreditBytes(100)
        .setStream(
            io.github.naharoo.ostrel.sdk.wire.StreamLimits.newBuilder().setMaxItemBytes(100));
  }

  static SessionServerFrame item(String call, int attempt, long seq, ByteString payload) {
    return SessionServerFrame.newBuilder()
        .setItem(
            io.github.naharoo.ostrel.sdk.wire.SessionItem.newBuilder()
                .setRef(EngineFixture.ref(call, attempt))
                .setSeq(seq)
                .setPayload(payload))
        .build();
  }

  static SessionServerFrame halfClose(String call, int attempt, long seq) {
    return SessionServerFrame.newBuilder()
        .setHalfClose(
            io.github.naharoo.ostrel.sdk.wire.SessionHalfClose.newBuilder()
                .setRef(EngineFixture.ref(call, attempt))
                .setSeq(seq))
        .build();
  }

  static SessionServerFrame credits(String call, int attempt, int items, long bytes) {
    return SessionServerFrame.newBuilder()
        .setStreamCredits(
            io.github.naharoo.ostrel.sdk.wire.SessionCredits.newBuilder()
                .setRef(EngineFixture.ref(call, attempt))
                .setItems(items)
                .setBytes(bytes))
        .build();
  }

  static SessionServerFrame streamEnd(String call, int attempt, String detailCode) {
    return SessionServerFrame.newBuilder()
        .setStreamEnd(
            io.github.naharoo.ostrel.sdk.wire.StreamEnd.newBuilder()
                .setRef(EngineFixture.ref(call, attempt))
                .setOutcome(
                    io.github.naharoo.ostrel.sdk.wire.Outcome.newBuilder()
                        .setCode(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.STREAM_INTERRUPTED)
                        .setDetailCode(detailCode)))
        .build();
  }

  static SessionServerFrame frame(Invocation.Builder invocation) {
    return SessionServerFrame.newBuilder().setInvocation(invocation).build();
  }
}
