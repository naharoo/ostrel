# The Java refusal surface: blocked on 9d, and wider than one field

**Status: cannot be done on `wp/m9`.** The Java SDK on this branch is a **four-file skeleton** — `SdkName`,
`SdkNameTest`, `Testkit`, `TestkitWiringTest` — and holds no `ServeException`, no `ServeError`, nothing to fix:

```
$ git ls-files 'sdks/java/**/*.java' | wc -l
4
$ git grep -ln "ServeException\|ServeError" -- sdks/java
(nothing)
```

The real Java SDK is on `wp/m9d`: **271 Java files**, including
`sdks/java/ostrel-sdk/src/main/java/io/github/naharoo/ostrel/sdk/ServeException.java`. So this fix is **blocked on
9d's merge** after all, and not independent of it as was assumed. It is sequenced after the merge and before the
final gate, which is where it was wanted.

## What the gap is, read from 9d's file

**Read, not run.** `ServeException.java` was read in the `m9d` worktree, read-only; nothing there was built or
changed.

Comparing the two refusal surfaces field by field:

| What the node told the responder | TypeScript `ServeError` | Java `ServeException` |
|---|---|---|
| `kind` | `kind` | `kind()` |
| the status the session was refused with | `code` | **absent** |
| the node's own words about the refusal | `nodeMessage` | **absent** |
| why a registration was refused | `reason` | `rejectReason()` |
| what was wrong with it | `violations` | `violations()` |
| the contract of the one registration refused | `contract` | **absent** |
| its group | `group` | **absent** |

**Four accessors are missing, not one**, and every one of them is data the constructor already holds and discards
into prose:

```java
static ServeException refused(RpcCode code, String message) {
  return new ServeException(
      Kind.REFUSED, "the node refused the session " + code + ": " + message, null, null, List.of());
}
```

`code` and `message` are concatenated into the sentence and then dropped. The same happens in
`oneRegistrationRefused`, which takes a `Registrations.Refused which`, writes `which.contractPackage()` and
`which.group()` into the sentence, and keeps neither.

A caller that needs any of the four has to **take the sentence apart**, which is the thing the TypeScript fix exists
to prevent — its field doc says so outright: "`message` is the sentence built from it, which no caller should take
apart to get this back."

## Why the field cannot simply be called `message`

The same reason as in TypeScript, from the same kind of constraint. `Throwable.getMessage()` is **the prose** in
Java, as `Error.message` is in JavaScript: the host language has already taken the name for the human-readable
sentence. So the node's own words need a distinct name, and the two ports should use the same one —
**`nodeMessage()`**, matching `nodeMessage`, so that the divergence is the host language's and not ours. Rust and
Python are free to keep `message`, because nothing in those languages owns it.

## The fix, to apply after the merge

Test-first, in 9d's shape once its handoff settles the wording:

1. **A red test** asserting that a session refused with a status carries that status and the node's words
   separately: `kind() == REFUSED`, `code()` is the status, `nodeMessage()` is what the node said **as it said it**,
   and `getMessage()` is the sentence built from both. The test must fail before the accessors exist.
2. **A second red test** for `oneRegistrationRefused`: `contract()` and `group()` are readable without parsing the
   sentence.
3. Add the four fields and accessors, as `Optional<String>` where the TypeScript side is `string | undefined`
   (`code`, `nodeMessage`, `contract`, `group`), matching how `rejectReason()` already returns `Optional`.
4. Keep every existing sentence **byte-identical** — the sentences are asserted by conformance scenarios, and this
   change adds readable data beside them rather than altering them.
5. Run `ready-java` and the Java conformance leg.

## The finding this is really an instance of

Each of the four is **data the code had, reduced to prose, with no way back**. That is the same shape as the three
text-lagging-code findings elsewhere in this milestone, in the opposite direction: there, text asserted behaviour the
code did not have; here, code throws away structure that the text's reader will need. Both are a boundary where
something true stops being checkable — and the suite cannot see either, because a sentence that reads correctly to a
scenario is indistinguishable from a sentence built from fields a caller can still reach.
