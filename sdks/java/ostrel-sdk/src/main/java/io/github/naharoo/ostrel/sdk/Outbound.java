package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;

/** A frame of a stream the responder owes the node. */
sealed interface Outbound {
  /**
   * An item the handler sent.
   *
   * @param seq its number, from 1
   * @param payload its bytes
   */
  record Item(long seq, ByteString payload) implements Outbound {}

  /**
   * What the handler took of the caller's items, granted back.
   *
   * @param items how many items
   * @param bytes how many bytes
   */
  record Credits(int items, long bytes) implements Outbound {}
}
