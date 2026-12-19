package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;

class TestkitWiringTest {
  @Test
  void theTestkitSeesTheRuntimeItIsBuiltOn() {
    assertEquals("ostrel-java", Testkit.sdkName());
  }
}
