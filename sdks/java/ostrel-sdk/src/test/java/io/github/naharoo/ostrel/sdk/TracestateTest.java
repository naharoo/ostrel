package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.stream.Collectors;
import java.util.stream.IntStream;
import org.junit.jupiter.api.Test;

/**
 * The trace state a node sent, read by the rule the Rust SDK reads it by: the first 32 pieces, each
 * trimmed of spaces and tabs, a piece with no equals sign failing the whole text, and any failure
 * leaving no trace state at all. Every expectation is the header the Rust SDK writes back.
 */
class TracestateTest {
  private static String members(int count, String shape) {
    return IntStream.range(0, count)
        .mapToObj(index -> shape.formatted(index))
        .collect(Collectors.joining(","));
  }

  @Test
  void aTextOfMembersIsWrittenBackInTheOrderItCameIn() {
    assertEquals("vendor=1,other=two", Tracestate.normalized("vendor=1,other=two"));
  }

  @Test
  void noTextAndAnEmptyTextAreNoTraceState() {
    assertEquals("", Tracestate.normalized(""));
  }

  @Test
  void spacesAndTabsAroundAPieceAreTrimmedAndNothingElseIs() {
    assertEquals("a=1,b=2", Tracestate.normalized(" a=1 ,\tb=2\t"));
    assertEquals("a=x y", Tracestate.normalized("a=x y"));
  }

  @Test
  void anEmptyPieceIsSkipped() {
    assertEquals("a=1,b=2", Tracestate.normalized("a=1,, ,b=2"));
  }

  @Test
  void aTrailingCommaEndsTheTextAndIsNoPiece() {
    assertEquals("a=1", Tracestate.normalized("a=1,"));
    assertEquals("a=1", Tracestate.normalized("a=1,,"));
  }

  @Test
  void aPieceWithNoEqualsSignFailsTheWholeText() {
    assertEquals("", Tracestate.normalized("a=1,broken,b=2"));
  }

  @Test
  void everyEqualsSignAfterTheFirstThatStartsAValueIsDropped() {
    assertEquals("a=b", Tracestate.normalized("a==b"));
    assertEquals("a=", Tracestate.normalized("a="));
  }

  @Test
  void anEmptyKeyIsValid() {
    assertEquals("=1", Tracestate.normalized("=1"));
  }

  @Test
  void spacesBetweenAKeyAndItsEqualsSignAreInTheKeyWhichFailsTheText() {
    assertEquals("", Tracestate.normalized("a =1"));
  }

  @Test
  void aValueWithACommaOrAnEqualsSignFailsTheText() {
    assertEquals("", Tracestate.normalized("a=b=c"));
  }

  @Test
  void aValueHasNoCharacterSetSoASpaceAndANonAsciiCharacterAreKept() {
    assertEquals("a=hello wörld", Tracestate.normalized("a=hello wörld"));
  }

  @Test
  void aValueOf256BytesIsKeptAndOneOf257FailsTheText() {
    String longest = "v".repeat(256);
    assertEquals("a=" + longest, Tracestate.normalized("a=" + longest));
    assertEquals("", Tracestate.normalized("a=" + longest + "v"));
  }

  @Test
  void theLengthOfAValueIsInBytesNotCharacters() {
    String twoHundredAndFiftyTwoBytes = "é".repeat(126);
    assertEquals(
        "a=" + twoHundredAndFiftyTwoBytes,
        Tracestate.normalized("a=" + twoHundredAndFiftyTwoBytes));
    assertEquals("", Tracestate.normalized("a=" + "é".repeat(129)));
  }

  @Test
  void aKeyOf256BytesIsKeptAndOneOf257FailsTheText() {
    String longest = "k".repeat(256);
    assertEquals(longest + "=1", Tracestate.normalized(longest + "=1"));
    assertEquals("", Tracestate.normalized(longest + "k=1"));
  }

  @Test
  void aKeyIsLowerCaseLettersDigitsAndFourMarksAndStartsWithALetterOrADigit() {
    assertEquals("a_b-c*d/e0=1", Tracestate.normalized("a_b-c*d/e0=1"));
    assertEquals("0a=1", Tracestate.normalized("0a=1"));
    for (String key : new String[] {"A", "aB", "_a", "-a", "*a", "/a", "a.b", "a b", "é", "@a"}) {
      assertEquals("", Tracestate.normalized(key + "=1"), key);
    }
  }

  @Test
  void aKeyWithOneAtSignNamesAVendorOfAtMost13Bytes() {
    assertEquals("tenant@vendor1234567=1", Tracestate.normalized("tenant@vendor1234567=1"));
    assertEquals("", Tracestate.normalized("tenant@vendor12345678=1"));
  }

  @Test
  void aVendorOf14BytesFailsTheText() {
    assertEquals("a@" + "v".repeat(13) + "=1", Tracestate.normalized("a@" + "v".repeat(13) + "=1"));
    assertEquals("", Tracestate.normalized("a@" + "v".repeat(14) + "=1"));
  }

  @Test
  void aSecondAtSignOrAVendorThatDoesNotStartWithALetterOrADigitFailsTheText() {
    assertEquals("", Tracestate.normalized("a@b@c=1"));
    assertEquals("", Tracestate.normalized("a@_b=1"));
    assertEquals("a@=1", Tracestate.normalized("a@=1"));
  }

  @Test
  void aKeyThatIsAWholeKeyTwiceIsKeptTwiceInTheOrderItCameIn() {
    assertEquals("a=1,b=2,a=3", Tracestate.normalized("a=1,b=2,a=3"));
  }

  @Test
  void onlyTheFirst32PiecesAreExaminedSoAnInvalidOnePastTheThirtySecondIsNeverSeen() {
    String thirtyTwo = members(32, "k%d=v");
    assertEquals(thirtyTwo, Tracestate.normalized(thirtyTwo + ",invalid-has-no-equals-sign"));
    assertEquals(thirtyTwo, Tracestate.normalized(thirtyTwo + ",K=1,b=c=d"));
  }

  @Test
  void aThirtyThirdValidPieceIsDropped() {
    String thirtyTwo = members(32, "k%d=v");
    assertEquals(thirtyTwo, Tracestate.normalized(thirtyTwo + ",extra=1"));
  }

  @Test
  void aTrailingCommaNeverChangesWhatATextHoldsHoweverManyPiecesItHas() {
    for (int count : new int[] {1, 2, 31, 32, 33}) {
      String text = members(count, "k%d=v");
      assertEquals(Tracestate.normalized(text), Tracestate.normalized(text + ","), "" + count);
      assertEquals(Tracestate.normalized(text), Tracestate.normalized(text + ",,"), "" + count);
    }
  }

  @Test
  void anInvalidPieceAmongTheFirst32FailsTheText() {
    assertEquals("", Tracestate.normalized(members(31, "k%d=v") + ",K=1"));
  }

  @Test
  void theCapCountsEmptyPiecesThatAreSkippedAfterwards() {
    String text = members(30, "k%d=v") + ",,,extra=1";
    assertEquals(members(30, "k%d=v"), Tracestate.normalized(text));
    assertEquals(members(31, "k%d=v"), Tracestate.normalized(members(31, "k%d=v") + ",,extra=1"));
  }

  @Test
  void aTextThatIsWrittenBackReadsAsItself() {
    String written = Tracestate.normalized(" a=1 ,, tenant@vendor=x y,a==2,=3");
    assertEquals("a=1,tenant@vendor=x y,a=2,=3", written);
    assertEquals(written, Tracestate.normalized(written));
  }
}
