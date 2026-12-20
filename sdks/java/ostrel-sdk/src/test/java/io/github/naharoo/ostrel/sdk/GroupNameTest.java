package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import org.junit.jupiter.api.Test;

class GroupNameTest {
  private static String refused(String text) {
    return assertThrows(IllegalArgumentException.class, () -> GroupName.parse(text)).getMessage();
  }

  @Test
  void aGroupNameIsLowercaseLettersDigitsDotsUnderscoresAndHyphens() {
    assertEquals("g1", GroupName.parse("g1").value());
    assertEquals("1a.b_c-d", GroupName.parse("1a.b_c-d").toString());
    assertEquals("a".repeat(63), GroupName.parse("a".repeat(63)).value());
  }

  @Test
  void whatIsNoGroupNameIsRefusedWithTheReasonItIsNone() {
    assertEquals("group name is empty", refused(""));
    assertEquals("group name is 64 bytes long, longer than 63", refused("a".repeat(64)));
    assertEquals(
        "group name must start with a lowercase ASCII letter or digit, found 'A'", refused("Ab"));
    assertEquals(
        "group name must start with a lowercase ASCII letter or digit, found '-'", refused("-b"));
    assertEquals(
        "group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, found 'X'"
            + " at byte 2",
        refused("abX"));
    assertEquals(
        "group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, found 'é'"
            + " at byte 1",
        refused("aé"));
  }

  @Test
  void theLengthIsCountedInBytes() {
    assertEquals("group name is 64 bytes long, longer than 63", refused("é".repeat(32)));
  }
}
