package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class GatewaySessionTest {
  private static final Duration BOUND = Duration.ofSeconds(2);
  private static final Wait OPEN = Wait.named("sdk-session-open");

  private final ManualTime clock = ManualTime.startingAt(Instant.parse("2026-12-19T10:00:00Z"));
  private final ScriptedRpcs rpcs = new ScriptedRpcs();
  private final NumberedTokens source = new NumberedTokens();
  private final Gateway gateway =
      new Gateway(
          rpcs,
          NumberedTokens.over(source, clock),
          Backoff.drawnBy(window -> Duration.ZERO),
          clock.time(),
          Bounds.defaults());
  private final FakeLink link = new FakeLink();

  private static final io.github.naharoo.ostrel.sdk.wire.SessionClientFrame HELLO =
      SessionHandshake.hello(Optional.empty());

  @Test
  void aSessionIsOpenedWithItsHelloAndTheTokenTheClientHolds() throws Exception {
    rpcs.willSession(ScriptedRpcs.answered(link, 1));
    assertSame(link, gateway.session(HELLO, BOUND));
    assertEquals(
        List.of(new ScriptedRpcs.Sessioned(HELLO, new AccessToken("tok-1"))), rpcs.sessions());
  }

  @Test
  void aNodeThatNeverAnswersTheRpcIsLeftAfterTheBoundAndItsConnectionIsGivenUp() {
    Asking<SessionLink> silent = ScriptedRpcs.held(4);
    rpcs.willSession(silent);
    CompletableFuture<RpcFailed> opening =
        Background.run(() -> assertThrows(RpcFailed.class, () -> gateway.session(HELLO, BOUND)));
    rpcs.awaitSessions(1);
    silent.connected().complete(null);
    clock.awaitPending(OPEN, Moment.START.plus(BOUND));
    clock.advance(BOUND.minusNanos(1));
    assertFalse(opening.isDone());
    clock.advance(Duration.ofNanos(1));
    assertEquals(RpcFailed.Kind.NO_NODE_ANSWERED, Background.await(opening).kind());
    assertEquals(List.of(Optional.of(new Generation(4))), rpcs.abandoned());
    assertTrue(silent.answer().isCancelled());
  }

  @Test
  void aSessionTheNodeRefusesIsRefusedWithTheStatusItAnsweredWith() {
    rpcs.willSession(
        ScriptedRpcs.failed(new RpcStatus(RpcCode.PERMISSION_DENIED, "no", true, false), 1));
    RpcFailed failed = assertThrows(RpcFailed.class, () -> gateway.session(HELLO, BOUND));
    assertEquals(RpcFailed.Kind.REFUSED, failed.kind());
    assertEquals(RpcCode.PERMISSION_DENIED, failed.code());
    assertEquals("no", failed.getMessage());
  }

  @Test
  void aSessionTheNodeAnswersUnauthenticatedIsOpenedOnceMoreWithARenewedTokenAndNoMoreOften()
      throws Exception {
    rpcs.willSession(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 1))
        .willSession(ScriptedRpcs.answered(link, 2));
    assertSame(link, gateway.session(HELLO, BOUND));
    assertEquals(
        List.of(new AccessToken("tok-1"), new AccessToken("tok-2")),
        rpcs.sessions().stream().map(ScriptedRpcs.Sessioned::token).toList());

    rpcs.willSession(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 3))
        .willSession(ScriptedRpcs.failed(ScriptedRpcs.UNAUTHENTICATED, 4));
    RpcFailed refused = assertThrows(RpcFailed.class, () -> gateway.session(HELLO, BOUND));
    assertEquals(RpcCode.UNAUTHENTICATED, refused.code());
  }
}
