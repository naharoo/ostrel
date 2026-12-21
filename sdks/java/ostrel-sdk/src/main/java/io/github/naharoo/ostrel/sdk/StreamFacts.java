package io.github.naharoo.ostrel.sdk;

import io.grpc.ClientStreamTracer;
import io.grpc.Metadata;
import io.grpc.Status;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * What the stream of one rpc showed of its progress, and the one place that reads it to decide
 * whether the request was never written.
 *
 * <p>The status of grpc-java is {@code UNAVAILABLE} whether the connection could not be made or a
 * node read the request and died, so the status cannot say. The stream can: it is handed the
 * headers of the request exactly when a connection took it. The proof therefore is that the stream
 * never wrote its headers, or that the peer reset it {@code REFUSED_STREAM} before it said anything
 * at all. A {@code GOAWAY} proves nothing, and neither does anything else.
 *
 * <p>The rule errs toward written: a request handed to a connection may still have died there, and
 * is then not sent again, which can cost a call and never runs one twice.
 */
final class StreamFacts {
  private static final String REFUSED_STREAM = "REFUSED_STREAM";

  private final CompletableFuture<Void> headersWrittenSignal = new CompletableFuture<>();
  private final AtomicBoolean headersWritten = new AtomicBoolean();
  private final AtomicBoolean answered = new AtomicBoolean();
  private final AtomicBoolean trailersRead = new AtomicBoolean();

  /** The factory that gives the stream of an rpc this tracer. */
  ClientStreamTracer.Factory factory() {
    return new ClientStreamTracer.Factory() {
      @Override
      public ClientStreamTracer newClientStreamTracer(
          ClientStreamTracer.StreamInfo info, Metadata headers) {
        return new ClientStreamTracer() {
          @Override
          public void outboundHeaders() {
            headersWritten.set(true);
            headersWrittenSignal.complete(null);
          }

          @Override
          public void inboundHeaders() {
            answered.set(true);
          }

          @Override
          public void inboundHeaders(Metadata headers) {
            answered.set(true);
          }

          @Override
          public void inboundMessage(int seqNo) {
            answered.set(true);
          }

          @Override
          public void inboundTrailers(Metadata trailers) {
            answered.set(true);
            trailersRead.set(true);
          }
        };
      }
    };
  }

  /** Whether the headers of the request were handed to a connection. */
  boolean headersWritten() {
    return headersWritten.get();
  }

  /** Completes when the headers of the request are handed to a connection, and never otherwise. */
  CompletableFuture<Void> headersWrittenSignal() {
    return headersWrittenSignal;
  }

  /** Whether the peer said anything on the stream: headers, a message or trailers. */
  boolean answered() {
    return answered.get();
  }

  /** What the rpc that ended with {@code status} shows. */
  RpcStatus statusOf(Status status) {
    String message = status.getDescription() == null ? "" : status.getDescription();
    boolean writtenByGateway = trailersRead.get();
    return new RpcStatus(
        RpcCode.of(status.getCode()), message, writtenByGateway, provesNeverWritten(status));
  }

  private boolean provesNeverWritten(Status status) {
    if (status.isOk()) {
      return false;
    }
    if (!headersWritten.get()) {
      return true;
    }
    return !answered.get() && isRefusedStream(status);
  }

  private static boolean isRefusedStream(Status status) {
    String description = status.getDescription();
    return status.getCode() == Status.Code.UNAVAILABLE
        && description != null
        && description.contains(REFUSED_STREAM);
  }
}
