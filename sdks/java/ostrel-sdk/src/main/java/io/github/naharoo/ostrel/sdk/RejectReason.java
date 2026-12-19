package io.github.naharoo.ostrel.sdk;

/** Why a rejected call was refused. */
public enum RejectReason {
  /** The call was not refused, or the gateway gave no reason. */
  UNSPECIFIED,
  /** The caller is not authenticated. */
  UNAUTHENTICATED,
  /** The caller may not make the call. */
  PERMISSION_DENIED,
  /** An argument of the call is invalid. */
  INVALID_ARGUMENT,
  /** Something the call names does not exist. */
  NOT_FOUND,
  /** The request or the response is larger than the gateway carries. */
  PAYLOAD_TOO_LARGE,
  /** The call asks for something the gateway does not support. */
  UNSUPPORTED,
  /** The op's policy is invalid. */
  POLICY_INVALID,
  /** The caller's contract is not compatible with the registered one. */
  INCOMPATIBLE_CONTRACT,
  /** The gateway no longer supports this SDK version. */
  SDK_UNSUPPORTED;

  static RejectReason fromWire(int number) {
    RejectReason[] all = values();
    return number >= 0 && number < all.length ? all[number] : UNSPECIFIED;
  }
}
