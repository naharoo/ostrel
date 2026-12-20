package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.Registrations.Declared;
import io.github.naharoo.ostrel.sdk.Registrations.Grant;
import io.github.naharoo.ostrel.sdk.wire.Register;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import java.util.OptionalInt;
import org.junit.jupiter.api.Test;

class RegistrationsTest {
  static final RegId ONE = RegId.parse("r_01950000-0000-7000-8000-000000000001");
  static final RegId TWO = RegId.parse("r_01950000-0000-7000-8000-000000000002");
  static final String CALL_A = AttemptKeyTest.CALL_A;
  static final String CALL_B = AttemptKeyTest.CALL_B;

  private static Declared in(String group, int capacity, String... ops) {
    return new Declared(RegistrationTest.draft(group, capacity), RegistrationTest.handlers(ops));
  }

  static Registrations one(int capacity) {
    return Registrations.of(List.of(in("g1", capacity, "a.v1.S/M")));
  }

  static Registrations two() {
    return Registrations.of(List.of(in("g1", 2, "a.v1.S/M"), in("g2", 3, "b.v1.S/M")));
  }

  private static AttemptKey attempt(String call) {
    return new AttemptKey(call, "", 1);
  }

  @Test
  void theFirstRegistrationKeepsTheReferenceALoneRegistrationAlwaysHadAndTheOthersAreNumbered() {
    Registrations registrations =
        Registrations.of(
            List.of(in("g1", 1, "a.v1.S/M"), in("g2", 1, "b.v1.S/M"), in("g3", 1, "c.v1.S/M")));
    List<Register> registers = registrations.freshRegisters();
    assertEquals(
        List.of("registration", "registration-1", "registration-2"),
        registers.stream().map(Register::getRegRef).toList());
    assertEquals(List.of("g1", "g2", "g3"), registers.stream().map(Register::getGroup).toList());
    assertEquals(3, registrations.size());
  }

  @Test
  void aContractRegisteredTwiceInOneGroupIsRefusedNamingBothAndASecondGroupIsAllowed() {
    RegistrationException twice =
        assertThrows(
            RegistrationException.class,
            () ->
                Registrations.of(
                    List.of(
                        in("g1", 1, "a.v1.S/M"),
                        in("g2", 1, "b.v1.S/M"),
                        in("g1", 1, "a.v1.S/N"))));
    assertEquals(RegistrationException.Kind.REGISTRATION_REPEATED, twice.kind());
    assertEquals(
        "the contract `a.v1` is registered twice in the group `g1`, by registrations 1 and 3",
        twice.getMessage());
    assertEquals(
        2, Registrations.of(List.of(in("g1", 1, "a.v1.S/M"), in("g2", 1, "a.v1.S/N"))).size());
  }

  @Test
  void aFaultOfOneRegistrationIsNamedByItsPositionAndItsGroup() {
    RegistrationException fault =
        assertThrows(
            RegistrationException.class,
            () -> Registrations.of(List.of(in("g1", 1, "a.v1.S/M"), in("g2", 0, "b.v1.S/M"))));
    assertEquals(RegistrationException.Kind.IN_REGISTRATION, fault.kind());
    assertEquals(
        "registration 2 (group `g2`): the capacity is no capacity: a capacity of zero serves no"
            + " invocation",
        fault.getMessage());
    assertEquals(
        RegistrationException.Kind.CAPACITY, ((RegistrationException) fault.getCause()).kind());

    Declared noGroup = new Declared(new Draft(), RegistrationTest.handlers("a.v1.S/M"));
    assertEquals(
        "registration 1: a responder serves in a group, and none was named",
        assertThrows(RegistrationException.class, () -> Registrations.of(List.of(noGroup)))
            .getMessage());
  }

  @Test
  void aNodeThatHoldsNothingIsAskedForEveryRegistrationAndAResumingOneForTheOnesItLost() {
    Registrations registrations = two();
    assertEquals(2, registrations.freshRegisters().size());
    assertEquals(2, registrations.unboundRegisters().size());
    assertEquals(0, registrations.resumed().size());

    assertEquals(OptionalInt.of(0), registrations.confirm("registration", ONE));
    assertEquals(
        List.of("registration-1"),
        registrations.unboundRegisters().stream().map(Register::getRegRef).toList());
    List<Register> resumed = registrations.resumed();
    assertEquals(1, resumed.size());
    assertEquals(ONE.value(), resumed.get(0).getRegId());
    assertEquals("registration", resumed.get(0).getRegRef());
  }

  @Test
  void freshRegistersForgetTheIdsTheLastNodeGave() {
    Registrations registrations = one(1);
    registrations.confirm("registration", ONE);
    assertEquals("", registrations.freshRegisters().get(0).getRegId());
    assertEquals(List.of(), registrations.regIds());
    assertFalse(registrations.allConfirmed());
  }

  @Test
  void aRegisteredThatAnswersNoRegistrationAskedForIsNotConfirmed() {
    Registrations registrations = one(1);
    assertEquals(OptionalInt.empty(), registrations.confirm("registration-1", ONE));
    assertEquals(OptionalInt.empty(), registrations.confirm("other", ONE));
    assertFalse(registrations.allConfirmed());
  }

  @Test
  void theNodeHoldsEveryRegistrationOnlyOnceEveryOneIsConfirmed() {
    Registrations registrations = two();
    assertFalse(registrations.allConfirmed());
    registrations.confirm("registration", ONE);
    assertFalse(registrations.allConfirmed());
    registrations.confirm("registration-1", TWO);
    assertTrue(registrations.allConfirmed());
    assertEquals(List.of(ONE, TWO), registrations.regIds());
    assertEquals(List.of(ONE, TWO), registrations.confirmedIds());
    assertTrue(registrations.holds(ONE));
    assertFalse(registrations.holds(RegId.parse("r_01950000-0000-7000-8000-000000000003")));
  }

  @Test
  void aNewSessionHasConfirmedNothingButRemembersTheIdsItAsksToResume() {
    Registrations registrations = one(1);
    registrations.confirm("registration", ONE);
    registrations.newSession();
    assertFalse(registrations.allConfirmed());
    assertEquals(List.of(), registrations.confirmedIds());
    assertEquals(List.of(ONE), registrations.regIds());
    assertEquals(1, registrations.resumed().size());
    assertEquals(0, registrations.unboundRegisters().size());
  }

  @Test
  void nothingIsGrantedUntilTheNodeHoldsEveryRegistrationThenTheCapacityLessWhatRuns() {
    Registrations registrations = two();
    assertEquals(List.of(), registrations.grants(List.of()));
    registrations.confirm("registration", ONE);
    assertEquals(List.of(), registrations.grants(List.of()));
    registrations.confirm("registration-1", TWO);
    assertEquals(List.of(new Grant(ONE, 2), new Grant(TWO, 3)), registrations.grants(List.of()));
    assertEquals(List.of(), registrations.grants(List.of()));
  }

  @Test
  void anAttemptCountsAgainstTheRegistrationThatTookItAndItsCreditIsGrantedAgainWhenItEnds()
      throws Exception {
    Registrations registrations = two();
    registrations.confirm("registration", ONE);
    registrations.confirm("registration-1", TWO);
    registrations.grants(List.of());
    assertEquals(1, registrations.charge(Optional.of(TWO), Optional.of(attempt(CALL_A))));
    assertEquals(0, registrations.charge(Optional.of(ONE), Optional.of(attempt(CALL_B))));
    assertEquals(List.of(), registrations.grants(List.of(attempt(CALL_A), attempt(CALL_B))));
    assertEquals(List.of(new Grant(TWO, 1)), registrations.grants(List.of(attempt(CALL_B))));
    assertEquals(List.of(new Grant(ONE, 1)), registrations.grants(List.of()));
    assertFalse(registrations.ownedBy(List.of(0, 1), attempt(CALL_A)));
    assertFalse(registrations.ownedBy(List.of(0, 1), attempt(CALL_B)));
  }

  @Test
  void anAttemptNoRegistrationTookDoesNotCountAgainstAnyAndIsNotOwned() {
    Registrations registrations = one(2);
    registrations.confirm("registration", ONE);
    assertEquals(List.of(new Grant(ONE, 2)), registrations.grants(List.of(attempt(CALL_A))));
    assertFalse(registrations.ownedBy(List.of(0), attempt(CALL_A)));
  }

  @Test
  void anInvocationWithoutAnIdIsChargedToTheOnlyRegistrationAndRefusedWhenThereAreSeveral()
      throws Exception {
    Registrations alone = one(1);
    alone.confirm("registration", ONE);
    alone.grants(List.of());
    assertEquals(0, alone.charge(Optional.empty(), Optional.empty()));

    Registrations several = two();
    several.confirm("registration", ONE);
    several.confirm("registration-1", TWO);
    several.grants(List.of());
    ChargeException unroutable =
        assertThrows(
            ChargeException.class, () -> several.charge(Optional.empty(), Optional.empty()));
    assertEquals(ChargeException.Kind.UNROUTABLE, unroutable.kind());
    assertEquals(
        "the invocation names no registration, and the responder holds several",
        unroutable.getMessage());
  }

  @Test
  void anInvocationNamingARegistrationNotConfirmedInThisSessionIsRefusedNamingIt() {
    Registrations registrations = one(1);
    ChargeException unknown =
        assertThrows(
            ChargeException.class, () -> registrations.charge(Optional.of(ONE), Optional.empty()));
    assertEquals(ChargeException.Kind.UNKNOWN, unknown.kind());
    assertEquals(
        "the invocation names `" + ONE + "`, which this responder does not hold",
        unknown.getMessage());
    assertEquals(ONE, unknown.regId());

    registrations.confirm("registration", ONE);
    registrations.newSession();
    assertEquals(
        ChargeException.Kind.UNKNOWN,
        assertThrows(
                ChargeException.class,
                () -> registrations.charge(Optional.of(ONE), Optional.empty()))
            .kind());
  }

  @Test
  void anInvocationNoCreditWasGrantedForIsAViolationOfTheNode() {
    Registrations registrations = one(1);
    registrations.confirm("registration", ONE);
    ChargeException unrequested =
        assertThrows(
            ChargeException.class,
            () -> registrations.charge(Optional.of(ONE), Optional.of(attempt(CALL_A))));
    assertEquals(ChargeException.Kind.UNREQUESTED, unrequested.kind());
    assertEquals(SessionViolation.Kind.CREDITS, unrequested.violation().kind());
  }

  @Test
  void theHandlerOfAnOpIsFoundInTheRegistrationThatServesIt() {
    Registrations registrations = two();
    assertTrue(registrations.handler(0, OpId.parse("a.v1.S/M")).isPresent());
    assertEquals(Optional.empty(), registrations.handler(0, OpId.parse("b.v1.S/M")));
    assertEquals(Optional.empty(), registrations.handler(5, OpId.parse("a.v1.S/M")));
  }

  @Test
  void aRegistrationIsDrainedAtItsOwnDeadlineAndTheLongestWaitIsTheLongestOfThem() {
    Draft slow = RegistrationTest.draft("g1", 1);
    slow.drainTimeout = Duration.ofSeconds(40);
    Draft quick = RegistrationTest.draft("g2", 1);
    quick.drainTimeout = Duration.ofSeconds(5);
    Registrations registrations =
        Registrations.of(
            List.of(
                new Declared(slow, RegistrationTest.handlers("a.v1.S/M")),
                new Declared(quick, RegistrationTest.handlers("b.v1.S/M"))));
    Moment asked = Moment.START.plus(Duration.ofSeconds(10));
    assertEquals(
        List.of(
            new Registrations.Deadline(0, asked.plus(Duration.ofSeconds(40))),
            new Registrations.Deadline(1, asked.plus(Duration.ofSeconds(5)))),
        registrations.drainDeadlines(asked));
    assertEquals(Duration.ofSeconds(40), registrations.longestDrainTimeout());
  }

  @Test
  void aRefusedRegistrationIsNamedByItsContractAndGroup() {
    Registrations registrations = two();
    Registrations.Refused refused = registrations.refused("registration-1").orElseThrow();
    assertEquals("b.v1", refused.contractPackage());
    assertEquals("g2", refused.group().value());
    assertEquals(Optional.empty(), registrations.refused("registration-2"));
    assertEquals("g2", registrations.group(1).orElseThrow().value());
    assertEquals(Optional.empty(), registrations.group(2));
  }

  @Test
  void anAttemptIsOwnedByTheRegistrationItWasChargedTo() throws Exception {
    Registrations registrations = two();
    registrations.confirm("registration", ONE);
    registrations.confirm("registration-1", TWO);
    registrations.grants(List.of());
    registrations.charge(Optional.of(TWO), Optional.of(attempt(CALL_A)));
    assertTrue(registrations.ownedBy(List.of(1), attempt(CALL_A)));
    assertFalse(registrations.ownedBy(List.of(0), attempt(CALL_A)));
    assertFalse(registrations.ownedBy(List.of(0, 1), attempt(CALL_B)));
  }
}
