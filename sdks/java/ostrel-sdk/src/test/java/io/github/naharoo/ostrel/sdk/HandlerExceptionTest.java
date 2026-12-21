package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import org.junit.jupiter.api.Test;

class HandlerExceptionTest {
  private static final Oops OOPS = new Oops("no");

  @Test
  void aDeclaredErrorCarriesTheErrorTheOpDeclaresAndVouchesForNothing() {
    HandlerException declared = HandlerException.declared(OOPS);
    assertEquals(HandlerException.Kind.DECLARED, declared.kind());
    assertSame(OOPS, declared.error());
    assertFalse(declared.isRetryable());
    assertEquals("", declared.text());
  }

  @Test
  void retryableAndAMessageAreCopiesThatLeaveTheOriginalAlone() {
    HandlerException declared = HandlerException.declared(OOPS);
    HandlerException retryable = declared.retryable();
    HandlerException told = retryable.withMessage("busy");
    assertTrue(retryable.isRetryable());
    assertFalse(declared.isRetryable());
    assertEquals("busy", told.text());
    assertTrue(told.isRetryable());
    assertEquals("", retryable.text());
    assertSame(OOPS, told.error());
    assertEquals(HandlerException.Kind.DECLARED, told.kind());
  }

  @Test
  void aMessageKeptWhenTheErrorIsThenMarkedRetryable() {
    HandlerException told = HandlerException.declared(OOPS).withMessage("busy").retryable();
    assertEquals("busy", told.text());
    assertTrue(told.isRetryable());
  }

  @Test
  void anUndeclaredErrorCarriesItsDescriptionAndItsCause() {
    HandlerException described = HandlerException.undeclared("the database refused");
    assertEquals(HandlerException.Kind.UNDECLARED, described.kind());
    assertEquals("the database refused", described.text());
    assertNull(described.getCause());
    assertNull(described.error());

    IllegalStateException cause = new IllegalStateException("down");
    HandlerException caused = HandlerException.undeclared(cause);
    assertSame(cause, caused.getCause());
    assertEquals("java.lang.IllegalStateException: down", caused.text());
  }

  @Test
  void aCancellationAndAnUndeclaredErrorVouchForNothingAndCarryNoMessage() {
    HandlerException cancelled = HandlerException.cancelled();
    assertEquals(HandlerException.Kind.CANCELLED, cancelled.kind());
    assertSame(cancelled, cancelled.retryable());
    assertSame(cancelled, cancelled.withMessage("x"));
    HandlerException undeclared = HandlerException.undeclared("x");
    assertSame(undeclared, undeclared.retryable());
    assertSame(undeclared, undeclared.withMessage("y"));
    assertFalse(cancelled.isRetryable());
  }

  @Test
  void aDeclaredErrorOfNothingIsRefused() {
    assertEquals(
        "error",
        assertThrows(NullPointerException.class, () -> HandlerException.declared(null))
            .getMessage());
  }
}
