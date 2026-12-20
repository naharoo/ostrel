package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;

/**
 * The items of a request-stream call, read as they arrive. Each item taken grants the responder
 * credit for one more.
 *
 * @param <Res> the message of an item
 */
public final class ServerStream<Res extends MessageLite> implements Incoming<Res> {
  private final StreamingCall call;
  private final ItemReader<Res> items;

  ServerStream(StreamingCall call, Op<?, Res, ?> op) {
    this.call = call;
    this.items = new ItemReader<>(call, op);
  }

  /**
   * The call this stream reads.
   *
   * @return the call id
   */
  public CallId callId() {
    return call.callId();
  }

  @Override
  public boolean hasNext() {
    return items.hasNext();
  }

  @Override
  public Res next() {
    return items.next();
  }

  /**
   * Asks Ostrel to stop the call, for every party waiting on it.
   *
   * @param reason why, at most 256 characters
   * @return where the call stands afterwards
   * @throws IllegalArgumentException if the reason is longer than the gateway keeps
   * @throws CallException if the gateway could not be asked
   */
  public CallSnapshot cancel(String reason) {
    return Cancels.of(call, reason);
  }

  /** Stops reading: the stream is closed, which a node reads as the caller leaving. */
  @Override
  public void close() {
    call.close();
  }
}
