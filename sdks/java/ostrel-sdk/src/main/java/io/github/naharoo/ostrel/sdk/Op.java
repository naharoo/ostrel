package io.github.naharoo.ostrel.sdk;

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
  private final String id;
  private final String contentHash;
  private final String requestTypeName;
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
      String id,
      String contentHash,
      String requestTypeName,
      Parser<Res> response,
      ErrorDecoder<E> errors) {
    this.id = id;
    this.contentHash = contentHash;
    this.requestTypeName = requestTypeName;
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
    if (id.isEmpty()) {
      throw new IllegalArgumentException("an op id is empty");
    }
    if (contentHash.isEmpty()) {
      throw new IllegalArgumentException("a content hash is empty");
    }
    if (requestTypeName.isEmpty()) {
      throw new IllegalArgumentException("a request type name is empty");
    }
    return new Op<>(id, contentHash, requestTypeName, response, errors);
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

  boolean isDeprecated() {
    return deprecated;
  }

  /**
   * The call of this op with {@code request}, once the options are checked against what the op
   * takes. Every refusal is local: nothing has reached the wire.
   */
  CallRequest prepare(Req message, CallOptions options) {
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
    if (keyFieldIsEmpty != null && keyFieldIsEmpty.test(message)) {
      throw refused("the idempotency key field `" + keyFieldPath + "` of `" + id + "` is empty");
    }
    CallRequest call =
        CallRequest.of(id, message.toByteArray())
            .requestType(requestTypeName)
            .compiledFrom(contentHash);
    options.timeout().ifPresent(call::timeout);
    options.onBehalfOf().ifPresent(call::onBehalfOf);
    options.targetGroup().ifPresent(call::targetGroup);
    options.idempotencyKey().ifPresent(call::idempotencyKey);
    options.metadata().forEach(call::metadata);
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

  private Res read(byte[] payload, Optional<CallId> callId) {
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
