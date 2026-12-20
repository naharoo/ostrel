package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.NoSuchElementException;
import java.util.Optional;

/** The items of a streaming call as the messages of an op, which a stream hands to its caller. */
final class ItemReader<Res extends MessageLite> {
  private final StreamingCall call;
  private final Op<?, Res, ?> op;
  private final Optional<CallId> callId;
  private Object taken;
  private boolean done;

  ItemReader(StreamingCall call, Op<?, Res, ?> op) {
    this.call = call;
    this.op = op;
    this.callId = Optional.of(call.callId());
  }

  synchronized boolean hasNext() {
    if (taken != null) {
      return true;
    }
    if (done) {
      return false;
    }
    return switch (call.next()) {
      case StreamingCall.Taken.Item item -> {
        taken = unreadableOr(item);
        yield true;
      }
      case StreamingCall.Taken.End end -> {
        done = true;
        yield false;
      }
      case StreamingCall.Taken.Failed failed -> {
        done = true;
        throw op.exceptionOf(failed.completion(), callId);
      }
    };
  }

  private Object unreadableOr(StreamingCall.Taken.Item item) {
    try {
      return op.read(item.payload().toByteArray(), callId);
    } catch (CallException unreadable) {
      return unreadable;
    }
  }

  @SuppressWarnings("unchecked")
  synchronized Res next() {
    if (!hasNext()) {
      throw new NoSuchElementException("the stream has no more items");
    }
    Object item = taken;
    taken = null;
    if (item instanceof CallException unreadable) {
      throw unreadable;
    }
    return (Res) item;
  }
}
