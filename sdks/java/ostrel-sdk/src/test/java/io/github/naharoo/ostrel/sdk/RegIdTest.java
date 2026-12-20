package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import org.junit.jupiter.api.Test;

class RegIdTest {
  private static final String UUID7 = "01950000-0000-7000-8000-000000000001";

  private static String refused(String text) {
    return assertThrows(IllegalArgumentException.class, () -> RegId.parse(text)).getMessage();
  }

  @Test
  void aRegistrationIdIsRAndAVersionSevenUuid() {
    assertEquals("r_" + UUID7, RegId.parse("r_" + UUID7).value());
    assertEquals("r_" + UUID7, RegId.parse("r_" + UUID7).toString());
  }

  @Test
  void whatIsNoRegistrationIdIsRefusedWithTheReasonItIsNone() {
    assertEquals("identifier is empty", refused(""));
    assertEquals("identifier contains whitespace", refused("r_ " + UUID7));
    assertEquals("identifier must start with `r_`", refused("c_" + UUID7));
    assertEquals(
        "identifier must continue with a lowercase, hyphenated UUID",
        refused("r_" + UUID7.toUpperCase(java.util.Locale.ROOT)));
    assertEquals(
        "identifier must continue with a lowercase, hyphenated UUID",
        refused("r_" + UUID7.replace("-", "")));
    assertEquals(
        "identifier must hold a version 7 UUID, found version 4",
        refused("r_01950000-0000-4000-8000-000000000001"));
    assertEquals(
        "identifier must hold an RFC 9562 variant UUID",
        refused("r_01950000-0000-7000-c000-000000000001"));
  }
}
