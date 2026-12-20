package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import java.time.Duration;
import java.util.Map;
import java.util.Optional;
import java.util.TreeMap;

/**
 * One request-response call as the SDK sends it: the request, the options it tightens and what the
 * contract says of the key of the op. A copy keeps the key and the client request id of the call,
 * so that every submission of one logical call is the same call to a node.
 */
final class CallRequest {
  private final String op;
  private final byte[] payload;
  private final String clientRequestId;
  private final Map<String, String> metadata;
  private String requestType = "";
  private String descriptorHash = "";
  private String onBehalfOf = "";
  private String targetGroup = "";
  private Duration timeout;
  private String idempotencyKey;
  private boolean keyedByRequest;
  private boolean deduplicatingOnItsHeaderKey;
  private TraceContext trace;

  private CallRequest(
      String op, byte[] payload, String clientRequestId, Map<String, String> metadata) {
    this.op = op;
    this.payload = payload;
    this.clientRequestId = clientRequestId;
    this.metadata = metadata;
  }

  /** A call of {@code op} carrying {@code payload}, with a client request id of its own. */
  static CallRequest of(String op, byte[] payload) {
    return new CallRequest(
        op, payload.clone(), Uuids.timeOrdered(System.currentTimeMillis()), new TreeMap<>());
  }

  /**
   * A call of {@code op} that carries no payload in its header: the opening of a stream-request or
   * a channel, whose items are sent afterwards.
   */
  static CallRequest opening(String op, CallOptions options) {
    return withOptions(
        new CallRequest(op, null, Uuids.timeOrdered(System.currentTimeMillis()), new TreeMap<>()),
        options);
  }

  /** A call of {@code op} carrying {@code payload} with every option the caller set. */
  static CallRequest of(String op, byte[] payload, CallOptions options) {
    return withOptions(of(op, payload), options);
  }

  private static CallRequest withOptions(CallRequest call, CallOptions options) {
    options.timeout().ifPresent(call::timeout);
    options.onBehalfOf().ifPresent(call::onBehalfOf);
    options.targetGroup().ifPresent(call::targetGroup);
    options.idempotencyKey().ifPresent(call::idempotencyKey);
    options.metadata().forEach(call::metadata);
    return call;
  }

  String op() {
    return op;
  }

  CallRequest requestType(String typeName) {
    this.requestType = typeName;
    return this;
  }

  CallRequest compiledFrom(String contentHash) {
    this.descriptorHash = contentHash;
    return this;
  }

  CallRequest onBehalfOf(String userToken) {
    this.onBehalfOf = userToken;
    return this;
  }

  CallRequest timeout(Duration timeout) {
    this.timeout = timeout;
    return this;
  }

  CallRequest targetGroup(String group) {
    this.targetGroup = group;
    return this;
  }

  CallRequest metadata(String name, String value) {
    this.metadata.put(name, value);
    return this;
  }

  CallRequest idempotencyKey(String key) {
    this.idempotencyKey = key;
    return this;
  }

  /** Says the op reads the call's key from the request, which the stub checked is there. */
  CallRequest keyedByRequest() {
    this.keyedByRequest = true;
    return this;
  }

  /** Says the contract has the op deduplicate on the key in the call's header. */
  CallRequest deduplicatingOnItsHeaderKey() {
    this.deduplicatingOnItsHeaderKey = true;
    return this;
  }

  /**
   * Gives the call a random key unless the caller named one, for an op that requires a key in its
   * header. The key is made here, once, so every submission of this call carries the same one.
   */
  CallRequest generatingAMissingKey() {
    if (idempotencyKey == null) {
      idempotencyKey = Uuids.random();
    }
    this.deduplicatingOnItsHeaderKey = true;
    return this;
  }

  /** This call with another timeout, which every other field of it keeps. */
  CallRequest withTimeout(Duration timeout) {
    CallRequest copy = copy();
    copy.timeout = timeout;
    return copy;
  }

  /**
   * This call carrying {@code trace} in its header, which every submission of it then sends, and
   * every other field of it kept.
   */
  CallRequest traced(Optional<TraceContext> trace) {
    CallRequest copy = copy();
    copy.trace = trace.orElse(null);
    return copy;
  }

  /** The trace context the header of this call carries, if it carries one. */
  Optional<TraceContext> trace() {
    return Optional.ofNullable(trace);
  }

  private CallRequest copy() {
    CallRequest copy = new CallRequest(op, payload, clientRequestId, new TreeMap<>(metadata));
    copy.requestType = requestType;
    copy.descriptorHash = descriptorHash;
    copy.onBehalfOf = onBehalfOf;
    copy.targetGroup = targetGroup;
    copy.timeout = timeout;
    copy.idempotencyKey = idempotencyKey;
    copy.keyedByRequest = keyedByRequest;
    copy.deduplicatingOnItsHeaderKey = deduplicatingOnItsHeaderKey;
    copy.trace = trace;
    return copy;
  }

  /**
   * Whether the node can tell a second submission of this call from a new one, which is the only
   * kind of call the SDK submits again.
   */
  boolean isKeyed() {
    return keyedByRequest
        || (deduplicatingOnItsHeaderKey && idempotencyKey != null && !idempotencyKey.isEmpty());
  }

  /** How long the caller gave the call, if it tightened that. */
  Optional<Duration> timeoutLimit() {
    return Optional.ofNullable(timeout);
  }

  /** Whether the caller named a key and named it empty, which no node reads as a key. */
  boolean namesAnEmptyKey() {
    return idempotencyKey != null && idempotencyKey.isEmpty();
  }

  /** The header that opens the call's {@code Invoke} stream. */
  CallHeader header() {
    CallHeader.Builder header =
        CallHeader.newBuilder()
            .setOp(op)
            .setOnBehalfOf(onBehalfOf)
            .setIdempotencyKey(idempotencyKey == null ? "" : idempotencyKey)
            .setTargetGroup(targetGroup)
            .putAllMetadata(metadata)
            .setDescriptorHash(descriptorHash)
            .setClientRequestId(clientRequestId)
            .setTypeName(requestType);
    if (payload != null) {
      header.setPayload(ByteString.copyFrom(payload));
    }
    if (timeout != null) {
      header.setTimeout(Durations.toProto(timeout));
    }
    if (trace != null) {
      header.setTrace(trace);
    }
    return header.build();
  }
}
