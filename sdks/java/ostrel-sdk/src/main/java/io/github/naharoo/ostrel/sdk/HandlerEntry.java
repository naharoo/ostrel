package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import com.google.protobuf.InvalidProtocolBufferException;
import com.google.protobuf.MessageLite;
import io.opentelemetry.api.trace.Span;
import io.opentelemetry.api.trace.StatusCode;
import io.opentelemetry.context.Context;
import io.opentelemetry.context.Scope;
import java.util.List;
import java.util.Objects;
import java.util.Optional;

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

  /** A handler of a streaming op that works on the bytes of the messages themselves. */
  @FunctionalInterface
  interface RawStreaming {
    byte[] handle(Ctx ctx, ByteString request, ItemSource incoming, ItemSink outgoing)
        throws HandlerException;
  }

  /** Runs one invocation of the op with what the runtime has of it. */
  @FunctionalInterface
  interface Runner {
    Handled run(Ctx ctx, ByteString request, ItemSource incoming, ItemSink outgoing);
  }

  private static final Propagation PROPAGATION = Propagation.global();

  private final OpId op;
  private final Op.Pattern pattern;
  private final Runner runner;

  private HandlerEntry(OpId op, Op.Pattern pattern, Runner runner) {
    this.op = op;
    this.pattern = pattern;
    this.runner = runner;
  }

  private static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      HandlerEntry of(
          Op<Req, Res, E> op, String entry, Object function, Runner runner, Op.Pattern... served) {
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
    return new HandlerEntry(id, op.pattern(), runner);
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
    return of(
        op,
        "unary",
        handler,
        (ctx, request, incoming, outgoing) ->
            reading(
                op,
                request,
                parsed -> new Handled.Response(handler.handle(ctx, parsed).toByteString())),
        Op.Pattern.UNARY,
        Op.Pattern.BROADCAST);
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
    return of(
        op,
        "requestStream",
        handler,
        (ctx, request, incoming, outgoing) ->
            reading(
                op,
                request,
                parsed -> {
                  handler.handle(ctx, parsed, Items.sender(outgoing));
                  return new Handled.Response(ByteString.EMPTY);
                }),
        Op.Pattern.REQUEST_STREAM);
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
    return of(
        op,
        "streamRequest",
        handler,
        (ctx, request, incoming, outgoing) ->
            answering(() ->
                new Handled.Response(
                    handler.handle(ctx, Items.incoming(incoming, op)).toByteString())),
        Op.Pattern.STREAM_REQUEST);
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
    return of(
        op,
        "channel",
        handler,
        (ctx, request, incoming, outgoing) ->
            answering(() -> {
              handler.handle(ctx, Items.incoming(incoming, op), Items.sender(outgoing));
              return new Handled.Response(ByteString.EMPTY);
            }),
        Op.Pattern.CHANNEL);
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
    return new HandlerEntry(
        op,
        Op.Pattern.UNARY,
        (ctx, request, incoming, outgoing) ->
            answering(() ->
                new Handled.Response(
                    ByteString.copyFrom(handler.handle(ctx, request.toByteArray())))));
  }

  /**
   * The handler of a streaming op that works on the bytes of the messages, which a conformance
   * driver serves with and no generated stub does.
   */
  static HandlerEntry rawStreaming(String id, Op.Pattern pattern, RawStreaming handler) {
    Objects.requireNonNull(handler, "handler");
    OpId op;
    try {
      op = OpId.parse(id);
    } catch (IllegalArgumentException unreadable) {
      throw new HandlersException(
          HandlersException.Kind.OP_UNREADABLE,
          "`" + id + "` is no op id: " + unreadable.getMessage());
    }
    if (pattern == Op.Pattern.UNARY || pattern == Op.Pattern.BROADCAST) {
      throw new HandlersException(
          HandlersException.Kind.WRONG_PATTERN,
          "`" + id + "` is a " + pattern.label() + " op, which a streaming handler does not serve");
    }
    return new HandlerEntry(
        op,
        pattern,
        (ctx, request, incoming, outgoing) ->
            answering(() ->
                new Handled.Response(
                    ByteString.copyFrom(handler.handle(ctx, request, incoming, outgoing)))));
  }

  OpId op() {
    return op;
  }

  Op.Pattern pattern() {
    return pattern;
  }

  /** The channels an invocation of this op must carry, none for a unary one. */
  Optional<StreamKind> streamKind() {
    return switch (pattern) {
      case UNARY, BROADCAST -> Optional.empty();
      case REQUEST_STREAM -> Optional.of(StreamKind.REQUEST_STREAM);
      case STREAM_REQUEST -> Optional.of(StreamKind.STREAM_REQUEST);
      case CHANNEL -> Optional.of(StreamKind.CHANNEL);
    };
  }

  /**
   * Runs the handler for one attempt. What it throws other than a {@link HandlerException} is a
   * panic, which the caller of this reports.
   */
  Handled run(Ctx ctx, ByteString request, ItemSource incoming, ItemSink outgoing) {
    return run(PROPAGATION, ctx, request, incoming, outgoing);
  }

  @SuppressWarnings("try")
  Handled run(
      Propagation propagation,
      Ctx ctx,
      ByteString request,
      ItemSource incoming,
      ItemSink outgoing) {
    Context handling = propagation.handling(op.toString(), ctx.callId(), ctx.trace());
    Span span = Span.fromContext(handling);
    boolean answered = false;
    try (Scope inSpan = handling.makeCurrent()) {
      Handled handled = runner.run(ctx, request, incoming, outgoing);
      answered = true;
      if (!(handled instanceof Handled.Response)) {
        span.setStatus(StatusCode.ERROR, "the handler did not answer with a response");
      }
      return handled;
    } finally {
      if (!answered) {
        span.setStatus(StatusCode.ERROR, "the handler did not finish");
      }
      span.end();
    }
  }

  private interface Body {
    Handled run() throws HandlerException;
  }

  private interface Reading<Req extends MessageLite> {
    Handled run(Req request) throws HandlerException;
  }

  private static <Req extends MessageLite> Handled reading(
      Op<Req, ?, ?> op, ByteString request, Reading<Req> body) {
    Req parsed;
    try {
      parsed = op.readRequest(request);
    } catch (InvalidProtocolBufferException unreadable) {
      return new Handled.Undeclared("the request does not decode: " + unreadable.getMessage());
    }
    return answering(() -> body.run(parsed));
  }

  private static Handled answering(Body body) {
    try {
      return body.run();
    } catch (HandlerException ended) {
      return switch (ended.kind()) {
        case DECLARED ->
            new Handled.Declared(
                ended.error().typeName(),
                ByteString.copyFrom(ended.error().payload()),
                ended.isRetryable(),
                ended.text());
        case UNDECLARED -> new Handled.Undeclared(ended.text());
        case CANCELLED -> new Handled.Stopped();
      };
    }
  }
}
