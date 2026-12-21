package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;

/**
 * A channel call: items sent by the caller and items sent back, each direction on its own credit.
 *
 * @param <Req> the message of an item the caller sends
 * @param <Res> the message of an item the responder sends
 */
public final class BidiStream<Req extends MessageLite, Res extends MessageLite>
    implements Sender<Req>, Incoming<Res> {
  private final StreamingCall call;
  private final ItemReader<Res> items;

  BidiStream(StreamingCall call, Op<Req, Res, ?> op) {
    this.call = call;
    this.items = new ItemReader<>(call, op);
  }

  /**
   * The call this stream is of.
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
   * Tells the responder no more items are coming. Items it sends are still read.
   *
   * @throws SendException if the sender was closed already or the call ended
   */
  public void halfClose() {
    call.halfClose();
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

  /** Gives the sender up, which cancels the call if it was not half-closed, and stops reading. */
  @Override
  public void close() {
    call.abandon();
    call.close();
  }
}
