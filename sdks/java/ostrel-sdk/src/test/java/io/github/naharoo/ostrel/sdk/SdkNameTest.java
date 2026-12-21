package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;

class SdkNameTest {
  @Test
  void theRuntimeNamesItselfOstrelJavaOnTheWire() {
    assertEquals("ostrel-java", SdkName.VALUE);
  }
}
