package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.BaggageText.Member;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

/**
 * The baggage header as the Rust SDK reads and writes it: members split on commas, a member's
 * properties kept as the text they came in, a value percent-encoded on the way out and decoded on
 * the way in, and what cannot be read dropped by itself.
 */
class BaggageTextTest {
  private static Member member(String key, String value, String properties) {
    return new Member(key, value, properties);
  }

  // ------------------------------------------------------------------ reading

  @Test
  void aMemberIsAKeyAValueAndItsPropertiesAsTheyCame() {
    assertEquals(
        List.of(member("a", "1", "x=y;z"), member("b", "2", "")),
        BaggageText.decode("a=1;x=y;z,b=2"));
  }

  @Test
  void noTextIsNoMember() {
    assertEquals(List.of(), BaggageText.decode(""));
  }

  @Test
  void aMemberWithNoEqualsSignIsDroppedAndTheOthersAreKept() {
    assertEquals(
        List.of(member("a", "1", ""), member("e", "5", "")),
        BaggageText.decode("a=1,not a member,e=5"));
  }

  @Test
  void aKeyAndAValueAreTrimmedAndAMembersPropertiesAreTrimmedAsAWholeAndNotParsed() {
    assertEquals(
        List.of(member("k", "a b", "x = y ;z")), BaggageText.decode(" k = a%20b ; x = y ;z "));
  }

  @Test
  void whiteSpaceIsWhatUnicodeSaysItIsAsTheRustSdkTrimsIt() {
    assertEquals(List.of(member("k", "v", "p q")), BaggageText.decode(" k = v　; p q "));
    assertEquals(
        List.of(), BaggageText.decode("\u001fk=v"), "a unit separator is no white space to Rust");
    assertEquals(
        List.of(member("k", "\u001fv", "")),
        BaggageText.decode("k=%1Fv"),
        "an encoded one is a value like any other");
  }

  @Test
  void theValueIsEverythingAfterTheFirstEqualsSign() {
    assertEquals(List.of(member("a", "b=c", "")), BaggageText.decode("a=b=c"));
  }

  @Test
  void aKeyThatIsPercentEncodedIsAKeyAsItIsAndIsNeverDecoded() {
    assertEquals(List.of(member("b%20c", "2", "")), BaggageText.decode("b%20c=2"));
  }

  @Test
  void aKeyThatIsNotAnHttpTokenDropsItsMember() {
    for (String key : new String[] {"", " ", "a b", "a(b", "a/b", "a:b", "a\"b", "é"}) {
      assertEquals(List.of(), BaggageText.decode(key + "=1"), key);
    }
    assertEquals(
        List.of(member("!#$%&'*+-.^_`|~aZ09", "v", "")),
        BaggageText.decode("!#$%&'*+-.^_`|~aZ09=v"));
  }

  @Test
  void aValueThatIsNotPercentEncodedCorrectlyDropsItsMemberAlone() {
    for (String value : new String[] {"%zz", "%4", "%", "%FF", "%C3", "ok%"}) {
      assertEquals(
          List.of(member("a", "1", ""), member("c", "3", "")),
          BaggageText.decode("a=1,b=" + value + ",c=3"),
          value);
    }
  }

  @Test
  void aValueIsDecodedAsUtf8() {
    assertEquals(List.of(member("a", "é", "")), BaggageText.decode("a=%C3%A9"));
    assertEquals(List.of(member("a", "ana/maria", "")), BaggageText.decode("a=ana%2fmaria"));
    assertEquals(List.of(member("a", "é", "")), BaggageText.decode("a=é"));
  }

  @Test
  void theMembersOfOneKeyAreAllKeptInTheOrderTheyCameIn() {
    assertEquals(
        List.of(member("a", "1", ""), member("a", "2", "")), BaggageText.decode("a=1,a=2"));
  }

  // ------------------------------------------------------------------ writing

  @Test
  void aValueIsPercentEncodedExceptForLettersDigitsAndFourMarks() {
    assertEquals("AZaz09-._~", BaggageText.percentEncoded("AZaz09-._~"));
    assertEquals("ana%20maria", BaggageText.percentEncoded("ana maria"));
    assertEquals("a%2Cb%3Dc", BaggageText.percentEncoded("a,b=c"));
    assertEquals("%25%3B%2F%22", BaggageText.percentEncoded("%;/\""));
    assertEquals("%C3%A9%F0%9F%99%82", BaggageText.percentEncoded("é🙂"));
  }

  @Test
  void theHexDigitsOfAnEncodingAreUpperCase() {
    assertEquals("%0A%1F%7F", BaggageText.percentEncoded("\n\u001f\u007f"));
    assertEquals("%C3%BF", BaggageText.percentEncoded("ÿ"));
  }

  @Test
  void aValueDecodesToWhatWasEncoded() {
    for (String value : new String[] {"", "plain", "a b,c=d;e%f", "é", "🙂 z", "~-._"}) {
      assertEquals(
          Optional.of(value), BaggageText.percentDecoded(BaggageText.percentEncoded(value)), value);
    }
  }

  @Test
  void membersAreWrittenInTheOrderOfTheirKeyThenValueThenProperties() {
    assertEquals(
        "a=1,a=1;p,a=2,b=0",
        BaggageText.encode(
            List.of(
                member("b", "0", ""),
                member("a", "2", ""),
                member("a", "1", "p"),
                member("a", "1", ""))));
  }

  @Test
  void valuesAreOrderedByTheirUtf8BytesAndNotByTheirUtf16Units() {
    assertEquals(
        "k=%EF%BD%9E,k=%F0%9F%98%80",
        BaggageText.encode(List.of(member("k", "\uD83D\uDE00", ""), member("k", "\uFF5E", ""))));
  }

  @Test
  void aMemberWithPropertiesIsWrittenWithThemAfterASemicolonAsTheyAre() {
    assertEquals(
        "tier=a%20b;q=2,user=ana;prop=1;other",
        BaggageText.encode(
            List.of(member("user", "ana", "prop=1;other"), member("tier", "a b", "q=2"))));
  }

  @Test
  void aMemberWhoseKeyIsNoTokenIsNotWritten() {
    assertEquals(
        "my.key-1=v",
        BaggageText.encode(
            List.of(member("my.key-1", "v", ""), member("bad key", "v", ""), member("", "v", ""))));
  }

  @Test
  void noMembersAreNoText() {
    assertEquals("", BaggageText.encode(List.of()));
  }

  @Test
  void whatIsWrittenReadsAsTheMembersItWasWrittenFromWithTheirPropertiesIntact() {
    List<Member> members =
        List.of(
            member("a", "1", ""),
            member("a", "2", "p=1;q"),
            member("b", "é ,=;%", "x=y"),
            member("c", "", "z"));
    assertEquals(members, BaggageText.decode(BaggageText.encode(members)));
  }

  @Test
  void theTokenRuleAcceptsWhatTheWireDoes() {
    assertTrue(BaggageText.isToken("a-Z_0.~"));
    assertFalse(BaggageText.isToken(""));
    assertFalse(BaggageText.isToken("a b"));
    assertFalse(BaggageText.isToken("a,b"));
    assertFalse(BaggageText.isToken("a;b"));
  }
}
