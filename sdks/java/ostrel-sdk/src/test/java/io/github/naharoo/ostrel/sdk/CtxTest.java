package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;

class CtxTest {
  @Test
  void aCtxSaysWhichAttemptOfWhichCallToWhichOpItIs() {
    Ctx ctx = new Ctx("c_x", "g1", 3, OpId.parse("a.v1.S/M"));
    assertEquals("c_x", ctx.callId());
    assertEquals("g1", ctx.branch());
    assertEquals(3, ctx.attempt());
    assertEquals("a.v1.S/M", ctx.op());
  }
}
