package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import com.google.protobuf.InvalidProtocolBufferException;
import com.google.protobuf.MessageLite;
import com.google.protobuf.Parser;
import java.util.Optional;
import java.util.function.Predicate;

/**
 * One op of a contract as a stub declares it: the value the runtime calls, with what the contract
 * says of its delivery and its key.
 *
 * @param <Req> the request message
 * @param <Res> the response message
 * @param <E> the errors the op declares
 */
public final class Op<Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply> {
  /** What an op exchanges, which says which entry point of the client serves it. */
  enum Pattern {
    UNARY("unary"),
    REQUEST_STREAM("request-stream"),
    STREAM_REQUEST("stream-request"),
    CHANNEL("channel"),
    BROADCAST("broadcast");

    private final String label;

    Pattern(String label) {
      this.label = label;
    }

    String label() {
      return label;
    }
  }

  private final Pattern pattern;
  private final String id;
  private final String contentHash;
  private final String requestTypeName;
  private final Parser<Req> request;
  private final Parser<Res> response;
  private final ErrorDecoder<E> errors;
  private boolean atLeastOnce;
  private boolean keyedByRequest;
  private boolean keyedByHeader;
  private boolean generatingMissingKey;
  private boolean targetsGroup;
  private boolean deprecated;
  private String keyFieldPath;
  private Predicate<Req> keyFieldIsEmpty;

  private Op(
      Pattern pattern,
      String id,
      String contentHash,
      String requestTypeName,
      Parser<Req> request,
      Parser<Res> response,
      ErrorDecoder<E> errors) {
    this.pattern = pattern;
    this.id = id;
    this.contentHash = contentHash;
    this.requestTypeName = requestTypeName;
    this.request = request;
    this.response = response;
    this.errors = errors;
  }

  /**
   * A request-response op.
   *
   * @param id the op id, {@code package.Service/Method}
   * @param contentHash the content hash of the descriptor set the stub was generated from
   * @param requestTypeName the fully-qualified protobuf type of the request
   * @param request reads the request, which a stub passes so that the op names both messages
   * @param response reads the response
   * @param errors decodes the errors the op declares
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the op
   * @throws IllegalArgumentException if the id, the hash or the type name is empty
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Op<Req, Res, E> unary(
          String id,
          String contentHash,
          String requestTypeName,
          Parser<Req> request,
          Parser<Res> response,
          ErrorDecoder<E> errors) {
    return of(Pattern.UNARY, id, contentHash, requestTypeName, request, response, errors);
  }

  /**
   * An op whose response is a stream of items: the request is sent once, in the header of the call.
   *
   * @param id the op id, {@code package.Service/Method}
   * @param contentHash the content hash of the descriptor set the stub was generated from
   * @param requestTypeName the fully-qualified protobuf type of the request
   * @param request reads the request, which a stub passes so that the op names both messages
   * @param response reads one item of the response
   * @param errors decodes the errors the op declares
   * @param <Req> the request message
   * @param <Res> the message of an item of the response
   * @param <E> the errors the op declares
   * @return the op
   * @throws IllegalArgumentException if the id, the hash or the type name is empty
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Op<Req, Res, E> requestStream(
          String id,
          String contentHash,
          String requestTypeName,
          Parser<Req> request,
          Parser<Res> response,
          ErrorDecoder<E> errors) {
    return of(Pattern.REQUEST_STREAM, id, contentHash, requestTypeName, request, response, errors);
  }

  /**
   * An op whose request is a stream of items and whose response is one message.
   *
   * @param id the op id, {@code package.Service/Method}
   * @param contentHash the content hash of the descriptor set the stub was generated from
   * @param requestTypeName the fully-qualified protobuf type of an item of the request
   * @param request reads an item of the request, which a stub passes so that the op names both
   *     messages
   * @param response reads the response
   * @param errors decodes the errors the op declares
   * @param <Req> the message of an item of the request
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the op
   * @throws IllegalArgumentException if the id, the hash or the type name is empty
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Op<Req, Res, E> streamRequest(
          String id,
          String contentHash,
          String requestTypeName,
          Parser<Req> request,
          Parser<Res> response,
          ErrorDecoder<E> errors) {
    return of(Pattern.STREAM_REQUEST, id, contentHash, requestTypeName, request, response, errors);
  }

  /**
   * An op whose request and response are both streams of items.
   *
   * @param id the op id, {@code package.Service/Method}
   * @param contentHash the content hash of the descriptor set the stub was generated from
   * @param requestTypeName the fully-qualified protobuf type of an item of the request
   * @param request reads an item of the request, which a stub passes so that the op names both
   *     messages
   * @param response reads an item of the response
   * @param errors decodes the errors the op declares
   * @param <Req> the message of an item of the request
   * @param <Res> the message of an item of the response
   * @param <E> the errors the op declares
   * @return the op
   * @throws IllegalArgumentException if the id, the hash or the type name is empty
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Op<Req, Res, E> channel(
          String id,
          String contentHash,
          String requestTypeName,
          Parser<Req> request,
          Parser<Res> response,
          ErrorDecoder<E> errors) {
    return of(Pattern.CHANNEL, id, contentHash, requestTypeName, request, response, errors);
  }

  /**
   * An op that dispatches to every group of responders and answers one response per group.
   *
   * @param id the op id, {@code package.Service/Method}
   * @param contentHash the content hash of the descriptor set the stub was generated from
   * @param requestTypeName the fully-qualified protobuf type of the request
   * @param request reads the request, which a stub passes so that the op names both messages
   * @param response reads the response of a branch and of the call
   * @param errors decodes the errors the op declares
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the op
   * @throws IllegalArgumentException if the id, the hash or the type name is empty
   */
  public static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Op<Req, Res, E> broadcast(
          String id,
          String contentHash,
          String requestTypeName,
          Parser<Req> request,
          Parser<Res> response,
          ErrorDecoder<E> errors) {
    return of(Pattern.BROADCAST, id, contentHash, requestTypeName, request, response, errors);
  }

  private static <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Op<Req, Res, E> of(
          Pattern pattern,
          String id,
          String contentHash,
          String requestTypeName,
          Parser<Req> request,
          Parser<Res> response,
          ErrorDecoder<E> errors) {
    if (id.isEmpty()) {
      throw new IllegalArgumentException("an op id is empty");
    }
    if (contentHash.isEmpty()) {
      throw new IllegalArgumentException("a content hash is empty");
    }
    if (requestTypeName.isEmpty()) {
      throw new IllegalArgumentException("a request type name is empty");
    }
    return new Op<>(pattern, id, contentHash, requestTypeName, request, response, errors);
  }

  /**
   * Marks the op as delivering at least once, which makes a call of it safe to submit again when
   * the node can tell the second submission from a new call.
   *
   * @return this op
   */
  public Op<Req, Res, E> atLeastOnce() {
    this.atLeastOnce = true;
    return this;
  }

  /**
   * Marks the op's key as a field of the request.
   *
   * @return this op
   */
  public Op<Req, Res, E> keyedByRequest() {
    this.keyedByRequest = true;
    return this;
  }

  /**
   * Marks the op as taking its key in the call's header.
   *
   * @return this op
   */
  public Op<Req, Res, E> keyedByHeader() {
    this.keyedByHeader = true;
    return this;
  }

  /**
   * Marks the op as requiring a key in the call's header, which the runtime generates once per call
   * when the caller names none.
   *
   * @return this op
   */
  public Op<Req, Res, E> generatingMissingKey() {
    this.generatingMissingKey = true;
    return this;
  }

  /**
   * Names the request field the op's key is, and how to tell it is empty, so that an empty key
   * fails before anything is sent.
   *
   * @param path the field's path in the request
   * @param isEmpty true when the key field of the request is empty
   * @return this op
   */
  public Op<Req, Res, E> keyField(String path, Predicate<Req> isEmpty) {
    this.keyFieldPath = path;
    this.keyFieldIsEmpty = isEmpty;
    return this;
  }

  /**
   * Marks the op as one a call may name a target group of.
   *
   * @return this op
   */
  public Op<Req, Res, E> targetsGroup() {
    this.targetsGroup = true;
    return this;
  }

  /**
   * Marks the op as deprecated.
   *
   * @return this op
   */
  public Op<Req, Res, E> deprecated() {
    this.deprecated = true;
    return this;
  }

  String id() {
    return id;
  }

  Pattern pattern() {
    return pattern;
  }

  boolean isDeprecated() {
    return deprecated;
  }

  /** The request, or an item of the caller's, as a handler is given it. */
  Req readRequest(ByteString bytes) throws InvalidProtocolBufferException {
    return request.parseFrom(bytes);
  }

  /**
   * The call of this op with {@code request}, once the options are checked against what the op
   * takes. Every refusal is local: nothing has reached the wire.
   */
  CallRequest prepare(Req message, CallOptions options) {
    checkOptions(options);
    if (keyFieldIsEmpty != null && keyFieldIsEmpty.test(message)) {
      throw refused("the idempotency key field `" + keyFieldPath + "` of `" + id + "` is empty");
    }
    return prepared(message.toByteArray(), options);
  }

  /**
   * The call of a stream-request or a channel that carries no item in its header, once the options
   * are checked.
   */
  CallRequest prepareOpening(CallOptions options) {
    checkOptions(options);
    return CallRequest.opening(id, options).requestType(requestTypeName).compiledFrom(contentHash);
  }

  /**
   * The call of a stream-request or a channel whose header carries {@code first} as item one. The
   * item is serialised here and nowhere else, so that the bytes written are the bytes it was.
   */
  CallRequest prepareFirst(MessageLite first, CallOptions options) {
    checkOptions(options);
    return CallRequest.of(id, first.toByteArray(), options)
        .requestType(requestTypeName)
        .compiledFrom(contentHash);
  }

  /** Refuses the op if its pattern is not one {@code entry} serves, before anything is sent. */
  void requirePattern(String entry, Pattern... served) {
    for (Pattern candidate : served) {
      if (candidate == pattern) {
        return;
      }
    }
    StringBuilder labels = new StringBuilder();
    for (Pattern candidate : served) {
      if (labels.length() > 0) {
        labels.append(" and ");
      }
      labels.append(candidate.label);
    }
    throw refused(
        "`"
            + id
            + "` is a "
            + pattern.label
            + " op, and `"
            + entry
            + "` serves "
            + labels
            + " ops");
  }

  private void checkOptions(CallOptions options) {
    options
        .targetGroup()
        .filter(group -> !targetsGroup)
        .ifPresent(group -> {
          throw refused("`" + id + "` does not target a group");
        });
    boolean takesHeaderKey = keyedByHeader || generatingMissingKey;
    options
        .idempotencyKey()
        .ifPresent(key -> {
          if (!takesHeaderKey) {
            throw refused("`" + id + "` does not take an idempotency key in the call's header");
          }
          if (key.isEmpty()) {
            throw refused("the idempotency key of `" + id + "` is empty");
          }
        });
  }

  private CallRequest prepared(byte[] payload, CallOptions options) {
    CallRequest call =
        CallRequest.of(id, payload, options).requestType(requestTypeName).compiledFrom(contentHash);
    if (atLeastOnce && keyedByRequest) {
      call.keyedByRequest();
    }
    if (atLeastOnce && generatingMissingKey) {
      call.generatingAMissingKey();
    } else if (atLeastOnce && keyedByHeader) {
      call.deduplicatingOnItsHeaderKey();
    }
    return call;
  }

  /**
   * The response of the call, or the exception its end is. {@code callId} is the id of the call if
   * it was accepted.
   */
  Res resolve(Completion completion, Optional<CallId> callId) {
    return switch (completion) {
      case Completion.Response response -> read(response.payload(), callId);
      case Completion.Declared declared -> throw declaredBy(declared.error(), callId);
      case Completion.Failed failed ->
          throw new CallException(failed.failure(), callId.or(() -> failed.failure().callId()));
    };
  }

  /**
   * The exception a completion that is no response is, for a stream or a branch that ended in it.
   */
  CallException exceptionOf(Completion completion, Optional<CallId> callId) {
    return switch (completion) {
      case Completion.Response response ->
          throw new IllegalStateException("a response is no exception");
      case Completion.Declared declared -> declaredBy(declared.error(), callId);
      case Completion.Failed failed ->
          new CallException(failed.failure(), callId.or(() -> failed.failure().callId()));
    };
  }

  /** The message {@code payload} is, or the invalid response it is not. */
  Res read(byte[] payload, Optional<CallId> callId) {
    try {
      return response.parseFrom(payload);
    } catch (InvalidProtocolBufferException unreadable) {
      throw interrupted(
          new Interruption.UnreadableResponse(
              "the response does not decode: " + unreadable.getMessage(), Executed.YES),
          callId);
    }
  }

  private CallException declaredBy(DeclaredError error, Optional<CallId> callId) {
    try {
      if (errors.decode(error.typeName(), error.payload()).isPresent()) {
        return new CallException(error, callId);
      }
      return interrupted(
          new Interruption.UndeclaredError(error.typeName(), error.executed()), callId);
    } catch (InvalidProtocolBufferException unreadable) {
      return interrupted(
          new Interruption.UnreadableResponse(
              "the error `" + error.typeName() + "` does not decode: " + unreadable.getMessage(),
              error.executed()),
          callId);
    }
  }

  private static CallException interrupted(Interruption interruption, Optional<CallId> callId) {
    return new CallException(Failure.interrupted(interruption), callId);
  }

  private static CallException refused(String detail) {
    return new CallException(
        Failure.interrupted(new Interruption.InvalidRequest(detail)), Optional.empty());
  }
}
