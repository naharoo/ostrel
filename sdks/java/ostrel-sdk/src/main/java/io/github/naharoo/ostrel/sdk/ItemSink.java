package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;

/** Where the items a handler sends go, against the credit the caller granted. */
interface ItemSink {
  /**
   * Sends one item, waiting until the credit covers it.
   *
   * @throws SendException if it cannot be sent
   */
  void send(ByteString item);
}
