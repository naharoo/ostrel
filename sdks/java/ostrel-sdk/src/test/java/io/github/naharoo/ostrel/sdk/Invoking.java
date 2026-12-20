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

  static SessionServerFrame frame(Invocation.Builder invocation) {
    return SessionServerFrame.newBuilder().setInvocation(invocation).build();
  }
}
