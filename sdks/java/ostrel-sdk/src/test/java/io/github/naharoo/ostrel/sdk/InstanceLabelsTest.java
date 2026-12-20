package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import io.github.naharoo.ostrel.sdk.InstanceLabels.Label;
import java.util.ArrayList;
import java.util.List;
import org.junit.jupiter.api.Test;

class InstanceLabelsTest {
  private static RegistrationException refused(List<Label> labels) {
    return assertThrows(RegistrationException.class, () -> InstanceLabels.declared(labels));
  }

  @Test
  void labelsAreOrderedByWholeNameWhateverOrderTheyWereDeclaredIn() {
    InstanceLabels labels =
        InstanceLabels.declared(
            List.of(
                new Label("zone", "eu"),
                new Label("a", "1"),
                new Label("ab", "2"),
                new Label("Zed", "3"),
                new Label("a-b", "4")));
    assertEquals(List.of("Zed", "a", "a-b", "ab", "zone"), List.copyOf(labels.asMap().keySet()));
    assertEquals("eu", labels.asMap().get("zone"));
  }

  @Test
  void sixteenLabelsAndTwoHundredFiftySixBytesAreAllowed() {
    List<Label> sixteen = new ArrayList<>();
    for (int index = 0; index < 16; index++) {
      sixteen.add(new Label("l" + index, "v"));
    }
    assertEquals(16, InstanceLabels.declared(sixteen).asMap().size());
    assertEquals(
        1, InstanceLabels.declared(List.of(new Label("n", "v".repeat(255)))).asMap().size());
  }

  @Test
  void aLabelTheNodeWouldRefuseTheRegisterForIsRefusedHere() {
    List<Label> seventeen = new ArrayList<>();
    for (int index = 0; index < 17; index++) {
      seventeen.add(new Label("l" + index, "v"));
    }
    RegistrationException many = refused(seventeen);
    assertEquals(RegistrationException.Kind.LABELS_TOO_MANY, many.kind());
    assertEquals(
        "a responder instance declares 17 labels, more than the 16 allowed", many.getMessage());

    RegistrationException unnamed = refused(List.of(new Label("", "v")));
    assertEquals(RegistrationException.Kind.LABEL_NAME_EMPTY, unnamed.kind());
    assertEquals("an instance label has no name", unnamed.getMessage());

    RegistrationException long_ = refused(List.of(new Label("n", "v".repeat(256))));
    assertEquals(RegistrationException.Kind.LABEL_TOO_LONG, long_.kind());
    assertEquals(
        "the instance label `n` is 257 bytes long, longer than the 256 allowed",
        long_.getMessage());

    RegistrationException twice =
        refused(List.of(new Label("zone", "eu"), new Label("zone", "us")));
    assertEquals(RegistrationException.Kind.LABEL_DECLARED_TWICE, twice.kind());
    assertEquals("the instance label `zone` is declared twice", twice.getMessage());
  }

  @Test
  void theLengthOfALabelIsCountedInBytes() {
    assertEquals(
        "the instance label `é` is 257 bytes long, longer than the 256 allowed",
        refused(List.of(new Label("é", "v".repeat(255)))).getMessage());
  }
}
