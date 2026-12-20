package io.github.naharoo.ostrel.sdk;

import java.util.function.Function;

/** One of two values, for a parse that fails with a reason and not with an exception. */
sealed interface Either<L, R> {
  record Left<L, R>(L value) implements Either<L, R> {}

  record Right<L, R>(R value) implements Either<L, R> {}

  static <L, R> Either<L, R> left(L value) {
    return new Left<>(value);
  }

  static <L, R> Either<L, R> right(R value) {
    return new Right<>(value);
  }

  default <T> T fold(Function<L, T> onLeft, Function<R, T> onRight) {
    return switch (this) {
      case Left<L, R> left -> onLeft.apply(left.value());
      case Right<L, R> right -> onRight.apply(right.value());
    };
  }
}
