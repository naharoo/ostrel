package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.List;
import java.util.Objects;

/**
 * The function that serves one op, which a generated stub builds from the handler interface a
 * service's author implemented; nothing in here is meant to be written by hand.
 */
public final class HandlerEntry {
  /**
   * A handler of a unary or Broadcast op.
   *
   * @param <Req> the request message
   * @param <Res> the response message
   */
  @FunctionalInterface
  public interface Unary<Req extends MessageLite, Res extends MessageLite> {
    /**
     * Answers one request.
     *
     * @param ctx what the invocation says
     * @param request the request
     * @return the response
     * @throws HandlerException if the handler ends in an error
     */
    Res handle(Ctx ctx, Req request) throws HandlerException;
  }

  /**
   * A handler of a request-stream op.
   *
   * @param <Req> the request message
   * @param <Res> the message of an item of the response
   */
  @FunctionalInterface
  public interface RequestStream<Req extends MessageLite, Res extends MessageLite> {
    /**
     * Answers one request with items.
     *
     * @param ctx what the invocation says
     * @param request the request
     * @param out where the items are sent
     * @throws HandlerException if the handler ends in an error
     */
    void handle(Ctx ctx, Req request, Sender<Res> out) throws HandlerException;
  }

  /**
   * A handler of a stream-request op.
   *
   * @param <Req> the message of an item of the request
   * @param <Res> the response message
   */
  @FunctionalInterface
  public interface StreamRequest<Req extends MessageLite, Res extends MessageLite> {
    /**
     * Answers the items of a caller with one response.
     *
     * @param ctx what the invocation says
     * @param items the items of the caller
     * @return the response
     * @throws HandlerException if the handler ends in an error
     */
    Res handle(Ctx ctx, Incoming<Req> items) throws HandlerException;
  }

  /**
   * A handler of a channel op.
   *
   * @param <Req> the message of an item of the request
   * @param <Res> the message of an item of the response
   */
  @FunctionalInterface
  public interface Channel<Req extends MessageLite, Res extends MessageLite> {
    /**
     * Exchanges items with a caller.
     *
     * @param ctx what the invocation says
     * @param items the items of the caller
     * @param out where the items of the responder are sent
     * @throws HandlerException if the handler ends in an error
     */
    void handle(Ctx ctx, Incoming<Req> items, Sender<Res> out) throws HandlerException;
  }

  /** A handler of a unary op that reads and answers the bytes of the messages themselves. */
  @FunctionalInterface
  interface RawUnary {
    byte[] handle(Ctx ctx, byte[] request) throws HandlerException;
  }

  private final OpId op;
  private final Op.Pattern pattern;
  private final Object function;

  private HandlerEntry(OpId op, Op.Pattern pattern, Object function) {
    this.op = op;
    this.pattern = pattern;
    this.function = function;
  }

  private static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      HandlerEntry of(Op<Req, Res, E> op, String entry, Object function, Op.Pattern... served) {
    Objects.requireNonNull(function, "handler");
    OpId id;
    try {
      id = OpId.parse(op.id());
    } catch (IllegalArgumentException unreadable) {
      throw new HandlersException(
          HandlersException.Kind.OP_UNREADABLE,
          "`" + op.id() + "` is no op id: " + unreadable.getMessage());
    }
    if (!List.of(served).contains(op.pattern())) {
      StringBuilder labels = new StringBuilder();
      for (Op.Pattern pattern : served) {
        if (labels.length() > 0) {
          labels.append(" and ");
        }
        labels.append(pattern.label());
      }
      throw new HandlersException(
          HandlersException.Kind.WRONG_PATTERN,
          "`"
              + op.id()
              + "` is a "
              + op.pattern().label()
              + " op, and `HandlerEntry."
              + entry
              + "` serves "
              + labels
              + " ops");
    }
    return new HandlerEntry(id, op.pattern(), function);
  }

  /**
   * The handler of a unary or Broadcast op.
   *
   * @param op the op
   * @param handler the function that answers it
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the entry
   * @throws HandlersException if the op id is none or the op is of another pattern
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      HandlerEntry unary(Op<Req, Res, E> op, Unary<Req, Res> handler) {
    return of(op, "unary", handler, Op.Pattern.UNARY, Op.Pattern.BROADCAST);
  }

  /**
   * The handler of a request-stream op.
   *
   * @param op the op
   * @param handler the function that answers it
   * @param <Req> the request message
   * @param <Res> the message of an item of the response
   * @param <E> the errors the op declares
   * @return the entry
   * @throws HandlersException if the op id is none or the op is of another pattern
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      HandlerEntry requestStream(Op<Req, Res, E> op, RequestStream<Req, Res> handler) {
    return of(op, "requestStream", handler, Op.Pattern.REQUEST_STREAM);
  }

  /**
   * The handler of a stream-request op.
   *
   * @param op the op
   * @param handler the function that answers it
   * @param <Req> the message of an item of the request
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the entry
   * @throws HandlersException if the op id is none or the op is of another pattern
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      HandlerEntry streamRequest(Op<Req, Res, E> op, StreamRequest<Req, Res> handler) {
    return of(op, "streamRequest", handler, Op.Pattern.STREAM_REQUEST);
  }

  /**
   * The handler of a channel op.
   *
   * @param op the op
   * @param handler the function that answers it
   * @param <Req> the message of an item of the request
   * @param <Res> the message of an item of the response
   * @param <E> the errors the op declares
   * @return the entry
   * @throws HandlersException if the op id is none or the op is of another pattern
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      HandlerEntry channel(Op<Req, Res, E> op, Channel<Req, Res> handler) {
    return of(op, "channel", handler, Op.Pattern.CHANNEL);
  }

  /**
   * The handler of a unary op that works on the bytes of the messages, which a conformance driver
   * serves with and no generated stub does.
   */
  static HandlerEntry rawUnary(String id, RawUnary handler) {
    Objects.requireNonNull(handler, "handler");
    OpId op;
    try {
      op = OpId.parse(id);
    } catch (IllegalArgumentException unreadable) {
      throw new HandlersException(
          HandlersException.Kind.OP_UNREADABLE,
          "`" + id + "` is no op id: " + unreadable.getMessage());
    }
    return new HandlerEntry(op, Op.Pattern.UNARY, handler);
  }

  OpId op() {
    return op;
  }

  Op.Pattern pattern() {
    return pattern;
  }

  /** The function that serves the op, of the kind its pattern names. */
  Object function() {
    return function;
  }
}
