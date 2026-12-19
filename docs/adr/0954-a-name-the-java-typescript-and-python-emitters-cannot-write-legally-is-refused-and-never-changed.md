# 0954. A name the Java, TypeScript and Python emitters cannot write legally is refused, and never changed

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0081](0081-rust-codegen-protoc-gen-ostrel.md) decision 8 refuses a contract whose names the Rust mapping cannot keep apart, and avoids a Rust keyword with `r#`. The other languages have no raw identifier, and each derives several names from one op (`create`, `createAsync`, `startCreate`, `attachCreate`), which an op named `StartCreate` collides with.

## Decision

The emitters share one check, run before a line is written (`Scope`, `check_variants`). It refuses, naming the elements and the name, in this order: a name that is a **keyword** of the language (`default`, `class`, `def`), a name the stub **already uses** (a runtime type it imports, `handlers`, a member of `Object`), a **clash** with an earlier element's name in the same scope, and two declared errors of an op that become one variant. The Java emitter also refuses a service named `Ops`, `Client` or `Handler`, which its class would declare twice; a service named like one of its own error interfaces; and a message package whose first segment is a name every Java stub declares (`Ops`, `Client`, `Handler`, a runtime type), which would hide the package from the fully qualified names the stub writes. A keyword is refused, not mangled with a suffix: a method a caller cannot find by its op's name is worse than a refusal that says to rename the op. The scopes are those of the language: the top-level classes of a package (the services, the descriptor class and the classes protobuf-java writes there), the methods of a client, the methods of a handler, the nested types of a service, and the records of one op's declared errors.

## Consequences

A contract whose op is named `Default` or `Wait` cannot be generated for Java until the op is renamed, which is the same cost as a keyword in any language that has no escape. The check is one framework with one error type, so a refusal reads the same in every language but for the language's name.
