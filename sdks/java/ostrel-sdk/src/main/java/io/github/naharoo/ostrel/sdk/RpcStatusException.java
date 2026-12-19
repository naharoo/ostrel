package io.github.naharoo.ostrel.sdk;

/** An rpc that ended with no answer, with the status and what its stream showed. */
final class RpcStatusException extends Exception {
  private static final long serialVersionUID = 1L;

  private final transient RpcStatus status;

  RpcStatusException(RpcStatus status) {
    super(status.code() + (status.message().isEmpty() ? "" : ": " + status.message()));
    this.status = status;
  }

  RpcStatus status() {
    return status;
  }
}
