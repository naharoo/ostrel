package io.github.naharoo.ostrel.sdk;

/** How this runtime names itself to a node, which the Hello of a Session must agree with. */
final class SdkIdentity {
  private SdkIdentity() {}

  /** The value of the {@code ostrel-sdk} metadata of every rpc. */
  static String header() {
    return SdkName.VALUE + "/" + Runtime.version();
  }
}
