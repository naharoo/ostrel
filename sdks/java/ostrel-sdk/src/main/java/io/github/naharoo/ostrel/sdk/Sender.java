package io.github.naharoo.ostrel.sdk;

/**
 * What items are sent to: the request of a stream-request or a channel for a caller, the response
 * of a request-stream or a channel for a responder.
 *
 * @param <T> the message of an item
 */
public interface Sender<T> {
  /**
   * Sends one item, waiting until the credit the other side granted covers it.
   *
   * @param item the item
   * @throws SendException if the item cannot be sent, which {@link SendException#kind()} says why
   */
  void send(T item);
}
