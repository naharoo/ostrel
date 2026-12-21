package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.util.concurrent.CompletableFuture;

/** The two ends of an open Session as a responder uses them. */
interface SessionLink {
  /** The next frame of the node, or the end of the stream. One is asked for at a time. */
  CompletableFuture<StreamEvent<SessionServerFrame>> next();

  /** Writes a frame without waiting. */
  void send(SessionClientFrame frame);

  /** Ends what the responder writes, so that the node reads its last frames and ends its side. */
  void halfClose();

  /** Gives the stream up. */
  void cancel();
}
