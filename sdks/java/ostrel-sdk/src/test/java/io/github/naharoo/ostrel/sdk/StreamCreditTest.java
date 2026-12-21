package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import org.junit.jupiter.api.Test;

/** What a caller may still send on the channel up of a streaming call. */
class StreamCreditTest {
  private static final long U32_MAX = 4_294_967_295L;
  private static final long U64_MAX = -1L;

  @Test
  void anItemTakesOneItemAndItsLengthOfTheGrant() {
    StreamCredit credit = StreamCredit.of(3, 10);

    assertTrue(credit.tryTake(4));

    assertEquals(2, credit.items());
    assertEquals(6, credit.bytes());
  }

  @Test
  void anItemTheGrantCoversExactlyIsTaken() {
    StreamCredit credit = StreamCredit.of(1, 5);

    assertTrue(credit.tryTake(5));

    assertEquals(0, credit.items());
    assertEquals(0, credit.bytes());
  }

  @Test
  void anItemOfNoBytesStillSpendsAnItem() {
    StreamCredit credit = StreamCredit.of(1, 5);

    assertTrue(credit.tryTake(0));
    assertFalse(credit.tryTake(0));

    assertEquals(0, credit.items());
    assertEquals(5, credit.bytes());
  }

  @Test
  void noItemIsTakenWhenTheItemsAreSpentWhateverTheBytesLeft() {
    StreamCredit credit = StreamCredit.of(0, 100);

    assertFalse(credit.tryTake(1));

    assertEquals(0, credit.items());
    assertEquals(100, credit.bytes());
  }

  @Test
  void noItemIsTakenWhenTheBytesDoNotCoverItWhateverTheItemsLeftAndTheGrantIsLeftAsItWas() {
    StreamCredit credit = StreamCredit.of(5, 4);

    assertFalse(credit.tryTake(5));

    assertEquals(5, credit.items());
    assertEquals(4, credit.bytes());
    assertTrue(credit.tryTake(4));
  }

  @Test
  void aGrantAddsItemsAndBytes() {
    StreamCredit credit = StreamCredit.of(1, 2);

    credit.add(3, 40);

    assertEquals(4, credit.items());
    assertEquals(42, credit.bytes());
  }

  @Test
  void aGrantOfNoItemsAddsBytesAlone() {
    StreamCredit credit = StreamCredit.of(0, 2);

    credit.add(0, 1);

    assertEquals(0, credit.items());
    assertEquals(3, credit.bytes());
    assertFalse(credit.tryTake(0));
  }

  @Test
  void theItemsOfAGrantAreUnsigned32BitNumbers() {
    StreamCredit credit = StreamCredit.of(-1, 10);

    assertEquals(U32_MAX, credit.items());
    credit.add(-1, 0);
    assertEquals(2 * U32_MAX, credit.items());
    assertEquals(10, credit.bytes());
  }

  @Test
  void theBytesOfAGrantAreUnsigned64BitNumbers() {
    StreamCredit credit = StreamCredit.of(2, U64_MAX);

    assertTrue(credit.tryTake(Integer.MAX_VALUE));
    assertEquals(U64_MAX - Integer.MAX_VALUE, credit.bytes());
  }

  @Test
  void bytesAddedPastTheLargestNumberStayAtTheLargest() {
    StreamCredit credit = StreamCredit.of(1, 5);

    credit.add(0, U64_MAX);

    assertEquals(U64_MAX, credit.bytes());
    assertTrue(credit.tryTake(Integer.MAX_VALUE));
  }

  @Test
  void aGrantThatIsExactlyTheLargestBytesIsNotSaturatedEarly() {
    StreamCredit credit = StreamCredit.of(1, U64_MAX - 3);

    credit.add(0, 3);

    assertEquals(U64_MAX, credit.bytes());
    credit.add(0, 1);
    assertEquals(U64_MAX, credit.bytes());
  }

  @Test
  void everythingGrantedIsCountedWhetherOrNotItWasUsed() {
    StreamCredit credit = StreamCredit.of(2, 10);
    assertTrue(credit.tryTake(4));

    credit.add(3, 5);

    assertEquals(5, credit.grantedItems());
    assertEquals(15, credit.grantedBytes());
    assertEquals(4, credit.items());
    assertEquals(11, credit.bytes());
  }

  @Test
  void theBytesGrantedSaturateAsTheCreditDoes() {
    StreamCredit credit = StreamCredit.of(-1, U64_MAX - 1);

    credit.add(1, 5);

    assertEquals(U32_MAX + 1, credit.grantedItems());
    assertEquals(U64_MAX, credit.grantedBytes());
  }
}
