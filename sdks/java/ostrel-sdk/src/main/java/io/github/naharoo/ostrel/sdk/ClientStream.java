package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.Optional;

/**
 * A stream-request call: the items the caller sends and the one response that answers them. The
 * stream is closed with {@link #halfClose} when the items are all sent; {@link #close} gives the
 * sender up, which cancels a call whose items were not all sent.
 *
 * @param <Req> the message of an item the caller sends
 * @param <Res> the response message
 */
public final class ClientStream<Req extends MessageLite, Res extends MessageLite>
    implements Sender<Req>, AutoCloseable {
  private final StreamingCall call;
  private final Op<Req, Res, ?> op;

  ClientStream(StreamingCall call, Op<Req, Res, ?> op) {
    this.call = call;
    this.op = op;
  }

  /**
   * The call this stream sends to.
   *
   * @return the call id
   */
  public CallId callId() {
    return call.callId();
  }

  @Override
  public void send(Req item) {
    call.send(item.toByteString());
  }

  /**
   * Tells the responder no more items are coming. Items sent after it are refused.
   *
   * @throws SendException if the sender was closed already or the call ended
   */
  public void halfClose() {
    call.halfClose();
  }

  /**
   * Waits for the response the call ended with.
   *
   * @return the response
   * @throws CallException if the call ended without one
   */
  public Res response() {
    return op.resolve(call.response(), Optional.of(call.callId()));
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

  /**
   * Gives the sender up. A sender not half-closed yet cancels the call, because the responder would
   * wait for items that will never come; the response stays readable.
   */
  @Override
  public void close() {
    call.abandon();
  }
}
