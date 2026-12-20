package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.EngineFixture.welcome;

import io.github.naharoo.ostrel.sdk.wire.Result;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CompletableFuture;

abstract class CallingTest {
  static final String OP = "a.v1.S/M";
  static final String CALL = Invoking.CALL;
  static final RegId ONE = RegistrationsTest.ONE;
  static final RpcStatus GONE = new RpcStatus(RpcCode.UNAVAILABLE, "node gone", false, false);

  final Behaviours behaviours = new Behaviours();

  EngineFixture fixture(int capacity) {
    Registrations registrations =
        Registrations.of(
            List.of(
                new Registrations.Declared(
                    RegistrationTest.draft("g1", capacity), behaviours.handlers(OP))));
    return behaviours.observed(new EngineFixture(registrations, Duration.ofSeconds(30)));
  }

  static io.github.naharoo.ostrel.sdk.wire.Invocation.Builder invoke(
      String call, int attempt, String text) {
    return Invoking.unary(call, attempt, text).setOp(OP);
  }

  static List<Result> results(EngineFixture fixture) {
    return fixture.sent().stream()
        .filter(frame -> frame.getFrameCase() == FrameCase.RESULT)
        .map(SessionClientFrame::getResult)
        .toList();
  }

  static List<Integer> grants(EngineFixture fixture) {
    return fixture.sent().stream()
        .filter(frame -> frame.getFrameCase() == FrameCase.GRANT)
        .map(frame -> frame.getGrant().getN())
        .toList();
  }

  CompletableFuture<Ended> session(EngineFixture fixture, String... capabilities) {
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", capabilities), ONE);
    return ended;
  }

  static Ended end(EngineFixture fixture, CompletableFuture<Ended> ended) {
    fixture.link.serverEnds(GONE);
    return Background.await(ended);
  }

  static Result resultOf(EngineFixture fixture, String call) {
    return results(fixture).stream()
        .filter(result -> result.getRef().getCallId().equals(call))
        .findFirst()
        .orElseThrow(() -> new AssertionError("no result for " + call));
  }
}
