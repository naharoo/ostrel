package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.RuntimeRange.Admission.ADMITTED;
import static io.github.naharoo.ostrel.sdk.RuntimeRange.Admission.MALFORMED_RANGE;
import static io.github.naharoo.ostrel.sdk.RuntimeRange.Admission.MALFORMED_RUNTIME;
import static io.github.naharoo.ostrel.sdk.RuntimeRange.Admission.OUTSIDE;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.util.List;
import org.junit.jupiter.api.Test;

class RuntimeRangeTest {
  private static void assertAll(RuntimeRange.Admission expected, List<List<String>> pairs) {
    for (List<String> pair : pairs) {
      assertEquals(
          expected,
          RuntimeRange.admission(pair.get(0), pair.get(1)),
          pair.get(0) + " " + pair.get(1));
    }
  }

  @Test
  void aRangeAdmitsTheReleaseItNamesAndTheLaterOnesOfItsCompatibilityLine() {
    assertAll(
        ADMITTED,
        List.of(
            List.of("^0.1.0", "0.1.0"),
            List.of("^0.1.0", "0.1.7"),
            List.of("^0.1.3", "0.1.3"),
            List.of("^1.2.3", "1.2.3"),
            List.of("^1.2.3", "1.2.4"),
            List.of("^1.2.3", "1.3.0"),
            List.of("^1.2.3", "1.99.99"),
            List.of("^0.0.3", "0.0.3"),
            List.of("^0.1.0", "0.1.0+build.5")));
  }

  @Test
  void aRangeExcludesTheReleasesBelowItsLowerBound() {
    assertAll(
        OUTSIDE,
        List.of(
            List.of("^0.1.1", "0.1.0"),
            List.of("^0.1.3", "0.1.2"),
            List.of("^1.2.3", "1.2.2"),
            List.of("^1.2.3", "1.1.9"),
            List.of("^1.2.3", "0.9.9"),
            List.of("^0.1.0", "0.0.9")));
  }

  @Test
  void aRangeExcludesTheReleasesAtAndAboveItsUpperBoundEvenWithBuildMetadata() {
    assertAll(
        OUTSIDE,
        List.of(
            List.of("^0.1.0", "0.2.0"),
            List.of("^0.1.0", "0.2.0+build.5"),
            List.of("^0.1.9", "0.2.0"),
            List.of("^1.2.3", "2.0.0"),
            List.of("^1.2.3", "3.0.0"),
            List.of("^0.0.3", "0.0.4"),
            List.of("^0.0.3", "0.1.0"),
            List.of("^0.0.3", "1.0.0")));
  }

  @Test
  void aDeclarationThatIsNoCaretRangeOfThreeNumbersIsMalformed() {
    for (String required :
        List.of(
            "",
            "^",
            "0.1.0",
            "^0.1",
            "^0.1.0.0",
            "^a.b.c",
            "^0.1.x",
            "^-1.0.0",
            "^0..0",
            "^0.1.0 ",
            " ^0.1.0",
            ">=0.1.0",
            "~0.1.0",
            "^0.1.0-",
            "^0.1.0-.",
            "^0.1.0-rc..1",
            "^0.1.0-rc.",
            "^0.1.0-rc.1+build.5",
            "^0.1.0+build.5",
            "^0.1.0-rc_1",
            "^99999999999999999999.0.0")) {
      assertEquals(
          MALFORMED_RANGE, RuntimeRange.admission(required, "0.1.0"), "[" + required + "]");
    }
  }

  @Test
  void aRuntimeThatIsNoVersionIsReportedAsSuch() {
    for (String runtime : List.of("", "0.1", "x.y.z", "0.1.0.0", "0.1.-1")) {
      assertEquals(
          MALFORMED_RUNTIME, RuntimeRange.admission("^0.1.0", runtime), "[" + runtime + "]");
    }
  }

  @Test
  void aPreReleaseIsBelowTheReleaseItPrecedesSoItIsOutsideARangeThatStartsThere() {
    assertAll(
        OUTSIDE,
        List.of(
            List.of("^0.1.0", "0.1.0-dev"),
            List.of("^0.2.0", "0.2.0-alpha.1"),
            List.of("^1.2.3", "1.2.3-rc.1"),
            List.of("^0.0.3", "0.0.3-rc.1"),
            List.of("^0.1.1", "0.1.1-dev+build.5")));
  }

  @Test
  void aPreReleaseOfTheNextLineOrOfALaterReleaseIsOutsideARangeThatNamesNoPreRelease() {
    assertAll(
        OUTSIDE,
        List.of(
            List.of("^0.1.0", "0.1.1-dev"),
            List.of("^0.1.0", "0.2.0-alpha.1"),
            List.of("^1.2.3", "2.0.0-rc.1"),
            List.of("^1.2.3", "1.3.0-rc.1"),
            List.of("^0.0.3", "0.0.4-alpha.1")));
  }

  @Test
  void aRangeThatNamesAPreReleaseAdmitsItAndWhatFollowsItOfItsLine() {
    assertAll(
        ADMITTED,
        List.of(
            List.of("^0.3.0-rc.1", "0.3.0-rc.1"),
            List.of("^0.3.0-rc.1", "0.3.0-rc.2"),
            List.of("^0.3.0-rc.1", "0.3.0-rc.10"),
            List.of("^0.3.0-rc.1", "0.3.0-rc.1.1"),
            List.of("^0.3.0-rc.1", "0.3.0-rc.1+build.5"),
            List.of("^0.3.0-rc.1", "0.3.0"),
            List.of("^0.3.0-rc.1", "0.3.9"),
            List.of("^1.0.0-beta.2", "1.0.0-beta.11"),
            List.of("^1.0.0-beta.2", "1.0.0-rc.1"),
            List.of("^1.0.0-beta.2", "1.0.0"),
            List.of("^1.0.0-1", "1.0.0-alpha"),
            List.of("^1.0.0-1", "1.0.0-2")));
  }

  @Test
  void aRangeThatNamesAPreReleaseExcludesThePreReleasesBelowItAndThoseOfOtherReleases() {
    assertAll(
        OUTSIDE,
        List.of(
            List.of("^0.3.0-rc.1", "0.3.0-alpha.1"),
            List.of("^0.3.0-rc.1", "0.3.0-rc"),
            List.of("^0.3.0-rc.1", "0.3.0-1"),
            List.of("^0.3.0-rc.1", "0.4.0-rc.1"),
            List.of("^0.3.0-rc.1", "0.3.1-rc.1"),
            List.of("^0.3.0-rc.1", "0.4.0"),
            List.of("^0.3.0-rc.1", "0.2.9"),
            List.of("^1.0.0-beta.2", "1.0.0-beta"),
            List.of("^1.0.0-beta.2", "1.0.0-beta.1"),
            List.of("^1.0.0-beta.2", "1.0.0-alpha.beta"),
            List.of("^1.0.0-beta.2", "2.0.0-beta.2")));
  }

  @Test
  void theRangeAStubDerivesFromThePreReleaseVersionOfItsWorkspaceAdmitsThatRuntime() {
    for (String version : List.of("0.3.0-rc.1", "1.4.2-beta.7+build.9")) {
      String derived = "^" + version.split("\\+", -1)[0];
      assertEquals(ADMITTED, RuntimeRange.admission(derived, version), derived);
    }
  }

  @Test
  void theRuntimeLinkedIsInTheRangeEveryStubOfThisReleaseDeclares() {
    assertEquals(ADMITTED, RuntimeRange.admission("^" + Runtime.version(), Runtime.version()));
    Runtime.require("^" + Runtime.version());
  }

  @Test
  void requireRefusesARuntimeOutsideTheRangeNamingBothVersions() {
    RuntimeException refused =
        assertThrows(IncompatibleRuntimeException.class, () -> Runtime.require("^99.0.0"));

    assertEquals(
        "the generated code needs another version of ostrel-sdk than the one linked: it requires ^99.0.0 and "
            + Runtime.version()
            + " is linked",
        refused.getMessage());
  }

  @Test
  void requireRefusesARangeThatIsNoCaretRange() {
    RuntimeException refused =
        assertThrows(IncompatibleRuntimeException.class, () -> Runtime.require(">=0.1.0"));

    assertEquals(
        "the generated code declares no runtime range of the form ^MAJOR.MINOR.PATCH[-PRE]: `>=0.1.0`",
        refused.getMessage());
  }
}
