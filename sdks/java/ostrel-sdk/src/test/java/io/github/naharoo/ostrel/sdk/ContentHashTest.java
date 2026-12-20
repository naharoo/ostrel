package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import org.junit.jupiter.api.Test;

class ContentHashTest {
  static final String DIGEST = "0123456789abcdef".repeat(4);

  private static String refused(String text) {
    return assertThrows(IllegalArgumentException.class, () -> ContentHash.parse(text)).getMessage();
  }

  @Test
  void aContentHashIsShaTwoFiftySixAndSixtyFourLowercaseHexDigits() {
    assertEquals("sha256:" + DIGEST, ContentHash.parse("sha256:" + DIGEST).value());
    assertEquals("sha256:" + DIGEST, ContentHash.parse("sha256:" + DIGEST).toString());
  }

  @Test
  void whatIsNoContentHashIsRefusedWithTheReasonItIsNone() {
    assertEquals("content hash must start with `sha256:`", refused(DIGEST));
    assertEquals("content hash must start with `sha256:`", refused(""));
    assertEquals(
        "content hash digest may contain only lowercase hex digits, found 'A' at character 2",
        refused("sha256:abA" + "0".repeat(61)));
    assertEquals(
        "content hash digest may contain only lowercase hex digits, found 'g' at character 0",
        refused("sha256:g"));
    assertEquals(
        "content hash digest is 63 characters long, expected 64",
        refused("sha256:" + DIGEST.substring(1)));
    assertEquals("content hash digest is 0 characters long, expected 64", refused("sha256:"));
    assertEquals(
        "content hash digest is 65 characters long, expected 64",
        refused("sha256:" + DIGEST + "0"));
  }
}
