package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.util.OptionalInt;
import org.junit.jupiter.api.Test;

class CreditsTest {
  @Test
  void theFirstGrantIsTheWholeCapacityAndNothingIsGrantedTwice() {
    Credits credits = new Credits(2);
    assertEquals(OptionalInt.of(2), credits.nextGrant(0));
    assertEquals(OptionalInt.empty(), credits.nextGrant(0));
  }

  @Test
  void aCreditTheNodeUsedIsGrantedAgainOnlyWhenItsAttemptHasEnded() throws SessionViolation {
    Credits credits = new Credits(2);
    credits.nextGrant(0);
    credits.invoked();
    assertEquals(OptionalInt.empty(), credits.nextGrant(1));
    assertEquals(OptionalInt.of(1), credits.nextGrant(0));
    assertEquals(OptionalInt.empty(), credits.nextGrant(0));
  }

  @Test
  void theGrantIsTheCapacityLessWhatRunsAndWhatTheNodeHolds() throws SessionViolation {
    Credits credits = new Credits(5);
    assertEquals(OptionalInt.of(5), credits.nextGrant(0));
    credits.invoked();
    credits.invoked();
    assertEquals(OptionalInt.empty(), credits.nextGrant(3));
    assertEquals(OptionalInt.of(1), credits.nextGrant(1));
  }

  @Test
  void moreAttemptsInFlightThanTheCapacityGrantNothing() {
    Credits credits = new Credits(2);
    assertEquals(OptionalInt.empty(), credits.nextGrant(3));
    assertEquals(OptionalInt.empty(), credits.nextGrant(2));
    assertEquals(OptionalInt.of(2), credits.nextGrant(0));
  }

  @Test
  void anInvocationNoCreditWasGrantedForIsAViolation() throws SessionViolation {
    Credits credits = new Credits(1);
    SessionViolation violation = assertThrows(SessionViolation.class, credits::invoked);
    assertEquals(SessionViolation.Kind.CREDITS, violation.kind());
    assertEquals(
        "the node sent an invocation the responder granted no credit for", violation.getMessage());
    credits.nextGrant(0);
    credits.invoked();
    assertThrows(SessionViolation.class, credits::invoked);
  }

  @Test
  void aNewSessionHoldsNoCreditUntilItIsGrantedSome() throws SessionViolation {
    Credits credits = new Credits(2);
    credits.nextGrant(0);
    credits.newSession();
    assertEquals(OptionalInt.of(2), credits.nextGrant(0));
    credits.newSession();
    assertThrows(SessionViolation.class, credits::invoked);
  }
}
