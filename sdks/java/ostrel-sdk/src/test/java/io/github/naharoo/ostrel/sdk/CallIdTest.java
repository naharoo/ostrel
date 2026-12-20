package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import org.junit.jupiter.api.Test;

class CallIdTest {
  private static final String VALID = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

  @Test
  void aCanonicalCallIdIsKeptAsWritten() {
    CallId id = CallId.parse(VALID);
    assertEquals(VALID, id.value());
    assertEquals(VALID, id.toString());
    assertEquals(CallId.parse(VALID), id);
    assertEquals(CallId.parse(VALID).hashCode(), id.hashCode());
    assertNotEquals(CallId.parse("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70"), id);
  }

  @Test
  void everyOtherSpellingIsRefusedNamingWhatWasWrong() {
    assertRefused("", "a call id is empty");
    assertRefused("c_0192f8a4 7b3c-7d2e-9f10-1a2b3c4d5e6f", "a call id contains whitespace");
    assertRefused(" " + VALID, "a call id contains whitespace");
    assertRefused("r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f", "a call id must start with `c_`");
    assertRefused(VALID.substring(2), "a call id must start with `c_`");
    assertRefused(
        "c_0192f8a47b3c7d2e9f101a2b3c4d5e6f",
        "a call id must continue with a lowercase, hyphenated version 7 UUID");
    assertRefused(
        VALID.toUpperCase(java.util.Locale.ROOT).replace("C_", "c_"),
        "a call id must continue with a lowercase, hyphenated version 7 UUID");
    assertRefused(
        "c_0192f8a4-7b3c-4d2e-9f10-1a2b3c4d5e6f",
        "a call id must continue with a lowercase, hyphenated version 7 UUID");
    assertRefused(
        "c_0192f8a4-7b3c-7d2e-0f10-1a2b3c4d5e6f",
        "a call id must continue with a lowercase, hyphenated version 7 UUID");
    assertRefused("c_", "a call id must continue with a lowercase, hyphenated version 7 UUID");
  }

  private static void assertRefused(String text, String message) {
    IllegalArgumentException refused =
        assertThrows(IllegalArgumentException.class, () -> CallId.parse(text), text);
    assertEquals(message, refused.getMessage(), text);
  }
}
