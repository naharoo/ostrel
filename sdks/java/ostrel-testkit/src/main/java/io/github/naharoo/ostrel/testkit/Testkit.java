package io.github.naharoo.ostrel.testkit;

import io.github.naharoo.ostrel.sdk.SdkName;

/** The test kit of the Java SDK: a node of the released image, started for a test. */
public final class Testkit {
  private Testkit() {}

  /**
   * The name the SDK under test sends to the node.
   *
   * @return the name of the runtime on the wire
   */
  public static String sdkName() {
    return SdkName.VALUE;
  }
}
