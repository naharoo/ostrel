package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import java.util.Optional;

/** The items the caller of a streaming attempt sent, read one at a time. */
interface ItemSource {
  /**
   * The next item, waiting for it.
   *
   * @return the item, or empty at the clean end
   * @throws IncomingException if the stream ended in an error, which it does once
   */
  Optional<ByteString> next();

  /** Stops reading. */
  void close();
}
