package io.github.naharoo.ostrel.sdk;

/** Why an rpc on the gateway answered no result. */
final class RpcFailed extends Exception {
  private static final long serialVersionUID = 1L;

  /** What kind of failure it is. */
  enum Kind {
    /** The gateway, or the transport under it, answered a status. */
    REFUSED,
    /** A node accepted the connection and answered nothing within the bound of an attempt. */
    NO_NODE_ANSWERED,
    /** The caller has no access token. */
    NO_TOKEN,
    /** The gateway broke the call protocol. */
    VIOLATED,
    /** Every sending of the request was proved never written. */
    UNWRITTEN
  }

  private final Kind kind;
  private final RpcCode code;
  private final transient TokenException token;
  private final transient ProtocolViolation violation;

  private RpcFailed(
      Kind kind, RpcCode code, String message, TokenException token, ProtocolViolation violation) {
    super(message);
    this.kind = kind;
    this.code = code;
    this.token = token;
    this.violation = violation;
  }

  static RpcFailed refused(RpcCode code, String message) {
    return new RpcFailed(Kind.REFUSED, code, message, null, null);
  }

  /**
   * What an rpc that ended with {@code status} says: the status the gateway answered, or, for a
   * connection that broke under it, that no node answered: {@code UNAVAILABLE}, which a call that
   * may have been admitted is resubmitted after.
   */
  static RpcFailed refused(RpcStatus status) {
    return refused(
        status.writtenByGateway() ? status.code() : RpcCode.UNAVAILABLE, status.message());
  }

  /** Every sending of the request was proved never written, so no node can have run the call. */
  static RpcFailed unwritten(RpcStatus status) {
    return new RpcFailed(Kind.UNWRITTEN, RpcCode.UNAVAILABLE, status.message(), null, null);
  }

  static RpcFailed noNodeAnswered() {
    return new RpcFailed(
        Kind.NO_NODE_ANSWERED,
        RpcCode.UNAVAILABLE,
        "no node answered within the bound of an attempt",
        null,
        null);
  }

  static RpcFailed noToken(TokenException token) {
    return new RpcFailed(Kind.NO_TOKEN, RpcCode.UNAUTHENTICATED, token.getMessage(), token, null);
  }

  static RpcFailed violated(ProtocolViolation violation) {
    return new RpcFailed(Kind.VIOLATED, RpcCode.INTERNAL, violation.message(), null, violation);
  }

  Kind kind() {
    return kind;
  }

  /** Why the caller has no token, of a failure of kind {@link Kind#NO_TOKEN}. */
  TokenException tokenFailure() {
    return token;
  }

  RpcCode code() {
    return code;
  }

  /**
   * What the SDK stood in for Ostrel with when the rpc that was to accept a call failed. The
   * execution stays unknown for every refusal: a node that refused the rpc may still have admitted
   * the call.
   */
  Interruption beforeAccepted() {
    return switch (kind) {
      case NO_TOKEN -> new Interruption.Unauthenticated(token);
      case REFUSED -> new Interruption.BeforeAccepted(new StreamBroken.Rpc(code, getMessage()));
      case NO_NODE_ANSWERED -> new Interruption.BeforeAccepted(new StreamBroken.NoNodeAnswered());
      case VIOLATED -> new Interruption.Protocol(violation);
      case UNWRITTEN ->
          new Interruption.BeforeAccepted(new StreamBroken.NeverWritten(code, getMessage()));
    };
  }

  /**
   * What the SDK stood in for Ostrel with when the rpc that was to attach to a call Ostrel accepted
   * failed. A caller with no token to write it with knows nothing of whether the call ran.
   */
  Interruption onAttach() {
    return switch (kind) {
      case NO_TOKEN -> new Interruption.AttachUnauthenticated(token);
      case UNWRITTEN -> new Interruption.BeforeAccepted(new StreamBroken.Rpc(code, getMessage()));
      case REFUSED, NO_NODE_ANSWERED, VIOLATED -> beforeAccepted();
    };
  }
}
