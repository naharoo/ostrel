package io.github.naharoo.ostrel.sdk;

import java.util.Iterator;
import java.util.Spliterator;
import java.util.Spliterators;
import java.util.stream.Stream;
import java.util.stream.StreamSupport;

/**
 * The items of a stream, read one at a time. {@link #hasNext} waits for the next item and answers
 * {@code false} at the clean end; a stream that ended in an error throws it from {@link #hasNext}
 * once and ends after that. An item that does not decode throws from {@link #next} and the stream
 * goes on.
 *
 * @param <T> the message of an item
 */
public interface Incoming<T> extends Iterator<T>, AutoCloseable {
  /**
   * The items as a Java stream, which waits for each as the iterator does.
   *
   * @return the stream
   */
  default Stream<T> stream() {
    return StreamSupport.stream(
            Spliterators.spliteratorUnknownSize(this, Spliterator.ORDERED), false)
        .onClose(this::close);
  }

  /** Stops reading. */
  @Override
  void close();
}
