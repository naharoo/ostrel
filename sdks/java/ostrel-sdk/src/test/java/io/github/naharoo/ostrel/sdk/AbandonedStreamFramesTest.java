package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.GatewayGrpc;
import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import io.grpc.Status;
import io.grpc.stub.StreamObserver;
import java.time.Instant;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.OptionalLong;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import org.junit.jupiter.api.Test;

/**
 * What goes on the wire when the SDK gives a stream up, as a real gRPC node reads it: a message is
 * a DATA frame, a half-close is a DATA frame that ends the stream, and a reset is RST_STREAM. The
 * node answers the headers of the stream and then nothing, so the stream stays open until the SDK
 * ends it.
 */
class AbandonedStreamFramesTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");

  /** What the node read on its one stream, in order. */
  private static final class Recording extends GatewayGrpc.GatewayImplBase {
    private final LinkedBlockingQueue<String> seen = new LinkedBlockingQueue<>();

    @Override
    public StreamObserver<InvokeClientFrame> invoke(StreamObserver<InvokeServerFrame> answers) {
      return new StreamObserver<>() {
        @Override
        public void onNext(InvokeClientFrame frame) {
          seen.add("DATA(" + frame.getFrameCase() + ")");
        }

        @Override
        public void onError(Throwable failure) {
          seen.add("RST_STREAM(" + Status.fromThrowable(failure).getCode() + ")");
        }

        @Override
        public void onCompleted() {
          seen.add("DATA(END_STREAM)");
        }
      };
    }

    List<String> take(int count) {
      List<String> frames = new ArrayList<>();
      while (frames.size() < count) {
        try {
          String next = seen.poll(Background.FAILURE_BOUND_SECONDS, TimeUnit.SECONDS);
          if (next == null) {
            throw new AssertionError("the node read only " + frames + ", not " + count + " frames");
          }
          frames.add(next);
        } catch (InterruptedException interrupted) {
          Thread.currentThread().interrupt();
          throw new AssertionError(interrupted);
        }
      }
      return frames;
    }

    /** What arrived beyond what was taken, which a test expects to be nothing. */
    List<String> rest() {
      return List.copyOf(seen);
    }
  }

  private static GrpcRpcs rpcsTo(FakeNode node) {
    return GrpcRpcs.over(
        new ConnectionPool(
            () -> GrpcRpcs.dial(node.endpoint(), Optional.empty(), Bounds.defaults())));
  }

  private static StreamingCall streaming(GrpcRpcs rpcs, ManualTime clock) {
    Conversation conversation =
        Background.await(
            rpcs.invokeStreaming(
                    CallHeader.newBuilder().setOp("acme.orders.v1.Feed/Sync").build(),
                    new AccessToken("tok-1"))
                .answer());
    AcceptedCall accepted =
        AcceptedCall.of(Frames.accepted().getAccepted())
            .fold(
                call -> call,
                violation -> {
                  throw new AssertionError(violation.message());
                });
    Calls calls =
        new Calls(
            new Gateway(
                rpcs,
                NumberedTokens.over(new NumberedTokens(), clock),
                Backoff.drawnBy(window -> window),
                clock.time(),
                Bounds.defaults()));
    return StreamingCall.start(
        new StreamingCall.Opened(
            calls, new CallStream(conversation, clock.time()), accepted, OptionalLong.empty()),
        StreamingCall.Pattern.STREAM_REQUEST);
  }

  @Test
  void aSenderDroppedBeforeItWasClosedWritesOneCancelFrameAndLeavesTheStreamOpen() {
    Recording node = new Recording();
    try (FakeNode fake = new FakeNode(node)) {
      GrpcRpcs rpcs = rpcsTo(fake);
      StreamingCall call = streaming(rpcs, ManualTime.startingAt(WALL));
      assertEquals(List.of("DATA(HEADER)"), node.take(1));

      call.abandon();

      assertEquals(List.of("DATA(CANCEL)"), node.take(1));
      assertEquals(List.of(), node.rest());
      call.close();
      assertEquals(List.of("RST_STREAM(CANCELLED)"), node.take(1));
      rpcs.close();
    }
  }

  @Test
  void aHalfCloseWritesOneFrameThatDoesNotEndTheStreamEither() {
    Recording node = new Recording();
    try (FakeNode fake = new FakeNode(node)) {
      GrpcRpcs rpcs = rpcsTo(fake);
      StreamingCall call = streaming(rpcs, ManualTime.startingAt(WALL));
      assertEquals(List.of("DATA(HEADER)"), node.take(1));

      call.halfClose();

      assertEquals(List.of("DATA(HALF_CLOSE)"), node.take(1));
      assertEquals(List.of(), node.rest());
      call.close();
      assertEquals(List.of("RST_STREAM(CANCELLED)"), node.take(1));
      rpcs.close();
    }
  }

  @Test
  void aReaderThatStopsEndsTheStreamWithAResetAndWritesNoFrame() {
    Recording node = new Recording();
    try (FakeNode fake = new FakeNode(node)) {
      GrpcRpcs rpcs = rpcsTo(fake);
      StreamingCall call = streaming(rpcs, ManualTime.startingAt(WALL));
      assertEquals(List.of("DATA(HEADER)"), node.take(1));

      call.close();

      assertEquals(List.of("RST_STREAM(CANCELLED)"), node.take(1));
      assertEquals(List.of(), node.rest());
      rpcs.close();
    }
  }

  @Test
  void aDetachFromARequestResponseCallWritesOneDetachFrameAndLeavesTheStreamOpen() {
    Recording node = new Recording();
    try (FakeNode fake = new FakeNode(node)) {
      GrpcRpcs rpcs = rpcsTo(fake);
      Conversation conversation =
          Background.await(
              rpcs.invoke(
                      CallHeader.newBuilder().setOp("acme.orders.v1.Orders/Create").build(),
                      new AccessToken("tok-1"),
                      Following.RESULT,
                      Link.SHARED)
                  .answer());
      assertEquals(List.of("DATA(HEADER)"), node.take(1));

      conversation.detach();

      assertEquals(List.of("DATA(DETACH)"), node.take(1));
      assertEquals(List.of(), node.rest());
      conversation.close();
      assertEquals(List.of("RST_STREAM(CANCELLED)"), node.take(1));
      rpcs.close();
    }
  }
}
