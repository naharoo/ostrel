package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.util.ArrayList;
import java.util.List;
import org.junit.jupiter.api.Test;

class OpIdTest {
  private static String refused(String text) {
    return assertThrows(IllegalArgumentException.class, () -> OpId.parse(text)).getMessage();
  }

  @Test
  void anOpIdIsReadAsItsPackageServiceAndMethod() {
    OpId id = OpId.parse("acme.orders.v1.Orders/Create");
    assertEquals("acme.orders.v1", id.contractPackage());
    assertEquals("Orders", id.service());
    assertEquals("Create", id.method());
    assertEquals("acme.orders.v1.Orders/Create", id.toString());
  }

  @Test
  void aPackageMayEndInAPreReleaseMajorVersion() {
    assertEquals("a.v2beta1", OpId.parse("a.v2beta1.S/M").contractPackage());
    assertEquals("a.v10alpha3", OpId.parse("a.v10alpha3.S/M").contractPackage());
  }

  @Test
  void whatIsNoOpIdIsRefusedWithTheReasonItIsNone() {
    assertEquals("OpId is empty", refused(""));
    assertEquals("OpId must separate the service from the method with `/`", refused("a.v1.S"));
    assertEquals("OpId has no method after `/`", refused("a.v1.S/"));
    assertEquals("OpId has no package before the service", refused("S/M"));
    assertEquals("OpId has no package before the service", refused(".S/M"));
    assertEquals("OpId has no service before `/`", refused("a.v1./M"));
    assertEquals("OpId service `1S` is not a protobuf identifier", refused("a.v1.1S/M"));
    assertEquals("OpId method `M-x` is not a protobuf identifier", refused("a.v1.S/M-x"));
    assertEquals(
        "OpId package is invalid: contract package segment `a-b` is not a protobuf identifier",
        refused("a-b.v1.S/M"));
    assertEquals(
        "OpId package is invalid: contract package must end with a major version segment such as"
            + " `v1` or `v2beta1`, found `orders`",
        refused("acme.orders.S/M"));
    assertEquals(
        "OpId package is invalid: contract package must end with a major version segment such as"
            + " `v1` or `v2beta1`, found `v01`",
        refused("a.v01.S/M"));
    assertEquals(
        "OpId package is invalid: contract package must end with a major version segment such as"
            + " `v1` or `v2beta1`, found `v1gamma1`",
        refused("a.v1gamma1.S/M"));
  }

  @Test
  void idsOrderByThePackageAsAWholeStringThenTheServiceThenTheMethod() {
    // `a.v1.zed/M` sorts after `a.v1.v2.X/M` as a whole string and before it by package: the
    // package `a.v1` is a prefix of the package `a.v1.v2`.
    List<OpId> ids = new ArrayList<>();
    for (String text :
        List.of(
            "a.v1.v2.X/M",
            "a.bc.v1.S/M",
            "a.v1.zed/M",
            "a.v1.Svc2/M",
            "a.b.v1.S/M",
            "a.v1.Svc/M",
            "a.v1.Svc/A")) {
      ids.add(OpId.parse(text));
    }
    ids.sort(null);
    assertEquals(
        List.of(
            "a.b.v1.S/M",
            "a.bc.v1.S/M",
            "a.v1.Svc/A",
            "a.v1.Svc/M",
            "a.v1.Svc2/M",
            "a.v1.zed/M",
            "a.v1.v2.X/M"),
        ids.stream().map(OpId::toString).toList());
  }

  @Test
  void twoIdsAreEqualExactlyWhenTheirTextsAre() {
    assertEquals(OpId.parse("a.v1.S/M"), OpId.parse("a.v1.S/M"));
    assertEquals(0, OpId.parse("a.v1.S/M").compareTo(OpId.parse("a.v1.S/M")));
  }
}
