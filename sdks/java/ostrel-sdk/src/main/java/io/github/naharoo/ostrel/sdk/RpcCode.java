package io.github.naharoo.ostrel.sdk;

import io.grpc.Status;

/**
 * The status an rpc of the gateway ended with when it carried no outcome of a call: what a node
 * writes ({@code UNAUTHENTICATED}, {@code UNAVAILABLE}, {@code RESOURCE_EXHAUSTED}, {@code
 * INVALID_ARGUMENT}, {@code NOT_FOUND}) and every other status a proxy between the caller and the
 * node may write.
 */
enum RpcCode {
  OK,
  CANCELLED,
  UNKNOWN,
  INVALID_ARGUMENT,
  DEADLINE_EXCEEDED,
  NOT_FOUND,
  ALREADY_EXISTS,
  PERMISSION_DENIED,
  RESOURCE_EXHAUSTED,
  FAILED_PRECONDITION,
  ABORTED,
  OUT_OF_RANGE,
  UNIMPLEMENTED,
  INTERNAL,
  UNAVAILABLE,
  DATA_LOSS,
  UNAUTHENTICATED;

  /** The one place a status of the transport becomes the SDK's. */
  static RpcCode of(Status.Code code) {
    return valueOf(code.name());
  }

  /**
   * Whether an rpc the gateway refused with this status is worth another attempt, which decides
   * whether a re-attach waits and tries again or reports the refusal to the caller.
   */
  boolean isTransient() {
    return switch (this) {
      case CANCELLED,
          UNKNOWN,
          DEADLINE_EXCEEDED,
          RESOURCE_EXHAUSTED,
          ABORTED,
          INTERNAL,
          UNAVAILABLE ->
          true;
      case OK,
          INVALID_ARGUMENT,
          NOT_FOUND,
          ALREADY_EXISTS,
          PERMISSION_DENIED,
          FAILED_PRECONDITION,
          OUT_OF_RANGE,
          UNIMPLEMENTED,
          DATA_LOSS,
          UNAUTHENTICATED ->
          false;
    };
  }
}
