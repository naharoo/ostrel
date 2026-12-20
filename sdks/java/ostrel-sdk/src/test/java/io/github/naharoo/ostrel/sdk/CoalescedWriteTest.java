package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;

import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import java.time.Instant;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

/**
 * The response headers, the {@code Accepted} frame and a failing status arriving in one write: the
 * node accepted the call, so the SDK must be told so before it is told the stream broke.
 */
@SuppressWarnings("unchecked")
class CoalescedWriteTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");

  private static RawPeer.Behaviour acceptedThenUnavailable() {
    return RawPeer.messagesAndStatusInOneWrite(14, "gone", Frames.accepted().toByteArray());
  }

  private static GrpcRpcs rpcsTo(RawPeer peer) {
    Endpoint endpoint = Endpoint.parse("http://127.0.0.1:" + peer.port());
    return GrpcRpcs.over(
        new ConnectionPool(() -> GrpcRpcs.dial(endpoint, Optional.empty(), Bounds.defaults())));
  }

  private static <T> T within(CompletableFuture<T> future) {
    return Background.await(future);
  }

  @Test
  void theAcceptedFrameIsReadBeforeTheStatusThatArrivedWithIt() {
    try (RawPeer peer = new RawPeer(acceptedThenUnavailable())) {
      GrpcRpcs rpcs = rpcsTo(peer);
      Conversation conversation =
          within(
              rpcs.invoke(
                      CallHeader.newBuilder().setOp("acme.orders.v1.Orders/Create").build(),
                      new AccessToken("tok-1"),
                      Following.RESULT,
                      Link.SHARED)
                  .answer());

      StreamEvent<InvokeServerFrame> first = within(conversation.next());
      StreamEvent<InvokeServerFrame> second = within(conversation.next());

      InvokeServerFrame accepted =
          ((StreamEvent.Frame<InvokeServerFrame>) assertInstanceOf(StreamEvent.Frame.class, first))
              .frame();
      assertEquals(InvokeServerFrame.FrameCase.ACCEPTED, accepted.getFrameCase());
      StreamEvent.End<InvokeServerFrame> end =
          (StreamEvent.End<InvokeServerFrame>) assertInstanceOf(StreamEvent.End.class, second);
      assertEquals(RpcCode.UNAVAILABLE, end.status().code());
      assertEquals("gone", end.status().message());
      rpcs.close();
    }
  }

  @Test
  void everyMessageThatArrivedWithTheStatusIsReadInOrderBeforeIt() {
    RawPeer.Behaviour behaviour =
        RawPeer.messagesAndStatusInOneWrite(
            14,
            "gone",
            Frames.accepted().toByteArray(),
            Frames.progress(40, "packing").toByteArray(),
            Frames.progress(60, "shipping").toByteArray());
    try (RawPeer peer = new RawPeer(behaviour)) {
      GrpcRpcs rpcs = rpcsTo(peer);
      Conversation conversation =
          within(
              rpcs.invoke(
                      CallHeader.newBuilder().setOp("acme.orders.v1.Orders/Create").build(),
                      new AccessToken("tok-1"),
                      Following.RESULT,
                      Link.SHARED)
                  .answer());

      java.util.List<String> seen = new java.util.ArrayList<>();
      StreamEvent<InvokeServerFrame> event;
      do {
        event = within(conversation.next());
        seen.add(
            event instanceof StreamEvent.Frame<InvokeServerFrame> frame
                ? frame.frame().getFrameCase().name()
                : "END");
      } while (!(event instanceof StreamEvent.End));

      assertEquals(java.util.List.of("ACCEPTED", "PROGRESS", "PROGRESS", "END"), seen);
      rpcs.close();
    }
  }

  @Test
  void aCallWhoseAcceptedArrivedWithABreakIsAcceptedAndNotBrokenBeforeAcceptance() {
    try (RawPeer peer = new RawPeer(acceptedThenUnavailable())) {
      ManualTime clock = ManualTime.startingAt(WALL);
      Gateway gateway =
          new Gateway(
              rpcsTo(peer),
              NumberedTokens.over(new NumberedTokens(), clock),
              Backoff.drawnBy(window -> window),
              clock.time(),
              Bounds.defaults());
      Calls calls = new Calls(gateway);

      Started started =
          within(
              Background.run(() ->
                  calls.start(
                      CallRequest.of("acme.orders.v1.Orders/Create", new byte[0]).keyedByRequest(),
                      Following.RESULT)));

      Started.Running running = assertInstanceOf(Started.Running.class, started);
      assertEquals(CallId.parse(Frames.CALL), running.running().call().callId());
      assertEquals(1, peer.streams());
    }
  }
}
