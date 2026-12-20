package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import io.github.naharoo.ostrel.sdk.InstanceLabels.Label;
import io.github.naharoo.ostrel.sdk.wire.Register;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class RegistrationTest {
  static final byte[] DESCRIPTOR = {7, 8, 9};

  static Handlers handlers(String... ops) {
    HandlerEntry[] entries = new HandlerEntry[ops.length];
    for (int index = 0; index < ops.length; index++) {
      entries[index] = HandlersTest.echo(ops[index]);
    }
    return Handlers.forContract(HandlersTest.HASH, DESCRIPTOR, entries);
  }

  static Draft draft(String group, int capacity) {
    Draft draft = new Draft();
    draft.group = group;
    draft.capacity = capacity;
    return draft;
  }

  private static RegistrationException refused(Draft draft, Handlers handlers) {
    return assertThrows(RegistrationException.class, () -> Registration.of(draft, handlers));
  }

  @Test
  void aRegistrationNamesAllTheHandledOpsInOpIdOrderUnlessToldOtherwise() {
    Registration registration =
        Registration.of(
            draft("g1", 4),
            handlers("a.v1.Svc2/M", "a.v1.Svc/M", "a.v1.Svc/A", "a.v1.zed/M", "a.v1.Svc/Z"));
    assertEquals(
        List.of("a.v1.Svc/A", "a.v1.Svc/M", "a.v1.Svc/Z", "a.v1.Svc2/M", "a.v1.zed/M"),
        registration.ops().stream().map(OpId::toString).toList());
    assertEquals("a.v1", registration.contractPackage());
    assertEquals("g1", registration.group().value());
    assertEquals(4, registration.capacity());
    assertEquals(Duration.ofSeconds(30), registration.drainTimeout());
  }

  @Test
  void onlyNarrowsTheOpsAndTheyAreOrderedWhateverOrderTheyWereNamedIn() {
    Draft draft = draft("g1", 1);
    draft.only = List.of("a.v1.Svc2/M", "a.v1.Svc/Z", "a.v1.zed/M", "a.v1.Svc/M", "a.v1.Svc/A");
    Registration registration =
        Registration.of(
            draft,
            handlers(
                "a.v1.Svc2/M",
                "a.v1.Svc/Z",
                "a.v1.zed/M",
                "a.v1.Svc/M",
                "a.v1.Svc/A",
                "a.v1.Other/M"));
    assertEquals(
        List.of("a.v1.Svc/A", "a.v1.Svc/M", "a.v1.Svc/Z", "a.v1.Svc2/M", "a.v1.zed/M"),
        registration.ops().stream().map(OpId::toString).toList());
  }

  @Test
  void theRegisterFrameSaysWhatTheNodeIsAskedFor() {
    Draft draft = draft("g1", 3);
    draft.labels = List.of(new Label("zone", "eu"), new Label("a", "1"), new Label("Zed", "2"));
    Registration registration = Registration.of(draft, handlers("a.v1.S/B", "a.v1.S/A"));

    Register fresh = registration.toWire(Optional.empty());
    assertEquals("registration", fresh.getRegRef());
    assertEquals("", fresh.getRegId());
    assertEquals("g1", fresh.getGroup());
    assertEquals(List.of("a.v1.S/A", "a.v1.S/B"), fresh.getOpsList());
    assertEquals(3, fresh.getCapacity());
    assertArrayEquals(DESCRIPTOR, fresh.getDescriptorSet().toByteArray());
    assertEquals(HandlersTest.HASH, fresh.getDescriptorHash());

    RegId id = RegId.parse("r_01950000-0000-7000-8000-000000000001");
    assertEquals(id.value(), registration.toWire(Optional.of(id)).getRegId());
  }

  @Test
  void theLabelsOfARegisterFrameAreOnTheWireInTheOrderOfTheirWholeNames() throws Exception {
    Draft draft = draft("g1", 3);
    draft.labels =
        List.of(
            new Label("zone", "eu"),
            new Label("ab", "2"),
            new Label("a-b", "4"),
            new Label("a", "1"),
            new Label("Zed", "3"));
    Register wire = Registration.of(draft, handlers("a.v1.S/M")).toWire(Optional.empty());
    Register read = Register.parseFrom(wire.toByteArray());
    assertEquals(
        List.of("Zed", "a", "a-b", "ab", "zone"), List.copyOf(read.getLabelsMap().keySet()));
  }

  @Test
  void aRegistrationWithNoGroupOrNoCapacityIsRefused() {
    Draft noGroup = new Draft();
    noGroup.capacity = 1;
    RegistrationException group = refused(noGroup, handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.GROUP_MISSING, group.kind());
    assertEquals("a responder serves in a group, and none was named", group.getMessage());

    Draft noCapacity = new Draft();
    noCapacity.group = "g1";
    RegistrationException capacity = refused(noCapacity, handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.CAPACITY_MISSING, capacity.kind());
    assertEquals("a responder needs a capacity, and none was set", capacity.getMessage());
  }

  @Test
  void aGroupThatIsNoGroupNameAndACapacityThatServesNothingAreRefusedWithTheReason() {
    RegistrationException group = refused(draft("G1", 1), handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.GROUP, group.kind());
    assertEquals(
        "`G1` is no group name: group name must start with a lowercase ASCII letter or digit, found"
            + " 'G'",
        group.getMessage());

    RegistrationException zero = refused(draft("g1", 0), handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.CAPACITY, zero.kind());
    assertEquals(
        "the capacity is no capacity: a capacity of zero serves no invocation", zero.getMessage());
    assertEquals(
        "the capacity is no capacity: a capacity of -3 serves no invocation",
        refused(draft("g1", -3), handlers("a.v1.S/M")).getMessage());
  }

  @Test
  void anOnlyThatNamesNoOpAnUnreadableOpAnUnhandledOpOrAnOpTwiceIsRefused() {
    Draft none = draft("g1", 1);
    none.only = List.of();
    RegistrationException empty = refused(none, handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.OPS_EMPTY, empty.kind());
    assertEquals("`only` names no op", empty.getMessage());

    Draft unreadable = draft("g1", 1);
    unreadable.only = List.of("nope");
    RegistrationException bad = refused(unreadable, handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.OP_UNREADABLE, bad.kind());
    assertEquals(
        "`nope` is no op id: OpId must separate the service from the method with `/`",
        bad.getMessage());

    Draft unhandled = draft("g1", 1);
    unhandled.only = List.of("a.v1.S/Other");
    RegistrationException missing = refused(unhandled, handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.OP_NOT_HANDLED, missing.kind());
    assertEquals("the handlers serve no op `a.v1.S/Other`", missing.getMessage());

    Draft twice = draft("g1", 1);
    twice.only = List.of("a.v1.S/M", "a.v1.S/M");
    RegistrationException repeated = refused(twice, handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.OP_LISTED_TWICE, repeated.kind());
    assertEquals("`only` names the op `a.v1.S/M` twice", repeated.getMessage());
  }

  @Test
  void theOpsOfOneRegistrationMustBelongToOneContract() {
    RegistrationException two = refused(draft("g1", 1), handlers("a.v1.S/M", "b.v1.S/M"));
    assertEquals(RegistrationException.Kind.OPS_OF_TWO_CONTRACTS, two.kind());
    assertEquals(
        "the ops of one registration belong to two contracts, `a.v1` and `b.v1`", two.getMessage());
  }

  @Test
  void theLabelsOfARegistrationAreCheckedLikeThoseOfAnInstance() {
    Draft draft = draft("g1", 1);
    draft.labels = List.of(new Label("zone", "eu"), new Label("zone", "us"));
    RegistrationException twice = refused(draft, handlers("a.v1.S/M"));
    assertEquals(RegistrationException.Kind.LABEL_DECLARED_TWICE, twice.kind());
  }

  @Test
  void theFirstFaultIsTheOneOfTheFirstThingCheckedInTheOrderGroupCapacityOps() {
    Draft draft = new Draft();
    draft.only = List.of();
    assertEquals(
        RegistrationException.Kind.GROUP_MISSING, refused(draft, handlers("a.v1.S/M")).kind());
    draft.group = "g1";
    assertEquals(
        RegistrationException.Kind.CAPACITY_MISSING, refused(draft, handlers("a.v1.S/M")).kind());
  }
}
