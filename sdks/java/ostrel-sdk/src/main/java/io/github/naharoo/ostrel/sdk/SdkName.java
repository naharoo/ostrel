package io.github.naharoo.ostrel.sdk;

/** The name this SDK sends in the {@code ostrel-sdk} metadata of every rpc and in its Hello. */
public final class SdkName {
  /** The name of this runtime on the wire. */
  public static final String VALUE = "ostrel-java";

  private SdkName() {}
}
