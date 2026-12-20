package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import com.google.protobuf.InvalidProtocolBufferException;
import com.google.protobuf.MessageLite;
import java.util.NoSuchElementException;
import java.util.Optional;

/** The ends a typed handler reads and writes items through, over the bytes the runtime moves. */
final class Items {
  private Items() {}

  static <T extends MessageLite> Sender<T> sender(ItemSink sink) {
    return item -> sink.send(item.toByteString());
  }

  static <T extends MessageLite> Incoming<T> incoming(ItemSource source, Op<T, ?, ?> op) {
    return new Decoding<>(source, op);
  }

  /** Reads the items as messages, an item that does not decode failing alone. */
  private static final class Decoding<T extends MessageLite> implements Incoming<T> {
    private final ItemSource source;
    private final Op<T, ?, ?> op;
    private ByteString taken;
    private boolean ended;

    Decoding(ItemSource source, Op<T, ?, ?> op) {
      this.source = source;
      this.op = op;
    }

    @Override
    public synchronized boolean hasNext() {
      if (taken != null) {
        return true;
      }
      if (ended) {
        return false;
      }
      try {
        Optional<ByteString> item = source.next();
        if (item.isEmpty()) {
          ended = true;
          return false;
        }
        taken = item.get();
        return true;
      } catch (IncomingException failed) {
        ended = true;
        throw failed;
      }
    }

    @Override
    public synchronized T next() {
      if (!hasNext()) {
        throw new NoSuchElementException("the stream has no more items");
      }
      ByteString item = taken;
      taken = null;
      try {
        return op.readRequest(item);
      } catch (InvalidProtocolBufferException unreadable) {
        throw IncomingException.undecodable(unreadable.getMessage());
      }
    }

    @Override
    public void close() {
      source.close();
    }
  }
}
