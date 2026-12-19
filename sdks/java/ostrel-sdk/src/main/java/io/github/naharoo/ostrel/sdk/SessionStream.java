package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import io.grpc.ClientCall;
import java.util.concurrent.CompletableFuture;

/** The {@code Session} of a responder: the frames it reads, and the frames it writes. */
final class SessionStream {
  private final Inbound<SessionServerFrame> frames;
  private final ClientCall<SessionClientFrame, SessionServerFrame> call;

  SessionStream(
      Inbound<SessionServerFrame> frames, ClientCall<SessionClientFrame, SessionServerFrame> call) {
    this.frames = frames;
    this.call = call;
  }

  CompletableFuture<StreamEvent<SessionServerFrame>> next() {
    return frames.next();
  }

  void send(SessionClientFrame frame) {
    call.sendMessage(frame);
  }

  /** Ends the stream. */
  void cancel() {
    call.cancel("the responder closed its session", null);
  }
}
