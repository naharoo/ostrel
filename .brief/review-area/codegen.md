# M9 review — codegen, goldens, contract fixtures, proto/, ADRs 0950–0957, spec §30

Tip `251843db7`, `git diff master...HEAD`. Read-only review: no cargo/just run. protoc is not installed on this host,
so the protoc-java claims below rest on the protoc **v28.3** sources (`src/google/protobuf/compiler/java/{context,names,name_resolver,helpers}.cc`,
fetched from the protobuf repository at that tag) and were not reproduced by running protoc.

## Findings, in priority order

### [MUST] The Java outer-class rule ignores nested messages and enums, which protoc checks recursively
`crates/ostrel-codegen/src/contract.rs:588-614` (`source_file_of`), `crates/ostrel-codegen/src/java/names.rs:13-25`
(`outer_class_name`), claimed in `docs/adr/0951-…md:12`.

- **What breaks:** `top_level_names` holds only the file's top-level messages, top-level enums and services. protoc-java
  appends `OuterClass` when the camel-cased file name equals the name of **any** message, nested message, enum or nested
  enum of the file. Take `orders.proto` with `message Quote { message Orders {} }` and an op on `Quote`. protoc-java
  writes `OrdersOuterClass.Quote`, but the stub names `acme.orders.v1.Orders.Quote`, so the Java stub does not compile.
  ADR 0951 says this follows "`protoc`'s own rules". It does not.
- **Evidence:** protoc v28.3 `name_resolver.cc:103-122`:
  ```
  bool MessageHasConflictingClassName(const Descriptor* message, ...) {
    if (CheckNameEquality(message->name(), classname) == equality_mode) return true;
    for (int i = 0; i < message->nested_type_count(); ++i)
      if (MessageHasConflictingClassName(message->nested_type(i), ...)) return true;
    for (int i = 0; i < message->enum_type_count(); ++i)
      if (CheckNameEquality(message->enum_type(i)->name(), classname) == equality_mode) return true;
  ```
  `HasConflictingClassName` (173-195) calls it for every top-level message. In `contract.rs:588-592`, `types` is
  `proto.message_type` names chained with `proto.enum_type` names, so there is no recursion.
  `java/names_test.rs:32-45` tests only top-level conflicts. No golden contains a nested type named like its file.
- **Fix:** collect nested message and enum names recursively for the outer-class check only. `top_level_types` must
  stay top-level, because `java_multiple_files` classes use it. Add a refused-and-accepted pair to `names_test.rs`:
  a nested `Orders` gives `OrdersOuterClass`, and a nested `Order` gives `Orders`.

### [MUST] The camel-case refusal that spec §30.8 and ADR 0954 promise "for every language" is untested, and it does not happen for proto2 files
`docs/spec/30-sdks-codegen.md:255`, `docs/adr/0954-…md:16`, `crates/ostrel-codegen/src/contract.rs:189`.

- **Claim:** "The plugin refuses, for every language, a contract with two fields of one message whose camel-cased names
  are the same … (`v2key` with `v2_key`, `order_id` with `orderID`, `foo` with `Foo`): `the request's files do not link:
  camel-case name of field 'v2key' conflicts with field 'v2_key'`."
- **Problem 1, no test:** no test in `crates/ostrel-codegen` builds such a pair. `grep -rn "conflicts with\|v2_key"`
  finds only the `#[error]` format string, and `v2key` appears only alone in the accessor tables. The refusal comes
  entirely from `prost-reflect` (`descriptor/build/names.rs:367-405` in 0.16.5). A dependency bump that drops or
  narrows that check would go unnoticed, and the Java and TypeScript emitters would then write code that does not compile.
- **Problem 2, false for proto2:** prost-reflect runs the check only for non-proto2 files
  (`names.rs:138`: `if self.pool.files[file as usize].syntax != Syntax::Proto2 { self.check_message_field_camel_case_names(..) }`).
  Nothing in codegen refuses proto2: `grep -i proto2` in `src/` finds nothing. For a proto2 contract whose key field
  is `foo1bar` beside `foo1_bar` (or `foo` beside `Foo`), protoc-java's capitalised names are equal (`Foo1Bar`).
  protoc then appends the field number to **both** (v28.3 `context.cc:127-131`, `if (name == other_name) { is_conflict[i] = is_conflict[j] = true; …`
  and `152-153` `StrAppend(&info.capitalized_name, field->number())`). `java::names::accessor_name` handles only the
  repeated-sibling `List`/`Count` case, so it writes `getFoo1Bar()`, a method that does not exist. The spec and ADR
  claim is false for proto2.
- **Fix:** add a contract test per language for the proto3 pair, asserting the exact link refusal. For proto2, either
  refuse a capitalised-name collision in codegen itself (the rule's own home, rather than relying on a dependency), or
  implement protoc-java's equal-name numbering and narrow the spec and ADR to proto3. Either way, test both directions.

### [MUST] The `ready-ts` CI job installs no protoc, but the TypeScript golden check it runs needs protoc
`.github/workflows/ci.yml:219-243` with `sdks/ts/checks/generate.mjs:18-35`, reached through `sdks/ts/package.json`
`"ready": … && npm run check:golden`.

- **What breaks:** `check:golden` is the only thing that type-checks the TypeScript goldens against the real SDK and
  drives one through a client. It shells out to `protoc` (`process.env.PROTOC ?? 'protoc'`). `ready-python`
  (`ci.yml:263-268`), `example-tests-python` (297-302) and the e2e job (94-99) each install the pinned protoc, with the
  comment "The same pinned protoc every other job installs". `ready-ts` installs none. Either the job fails at
  `check:golden`, or it uses whatever protoc the runner image has: unpinned, and different from the version that wrote
  the committed code. I could not confirm whether `ubuntu-latest` ships a protoc. Either outcome breaks the claim that
  CI type-checks the TS golden with the pinned toolchain.
- **Fix:** add the same "Install protoc" step to `ready-ts`.

### [SHOULD] The Java sibling-clash rule camel-cases a repeated sibling without protoc's forbidden-name `_`
`crates/ostrel-codegen/src/java/names.rs:118-130`.

- **What breaks:** protoc compares `CapitalizedFieldName(sibling) + "Count"/"List"`, and that name already carries the
  `_` decoration of a forbidden name. v28.3 `names.cc:84-99`: `FieldName` appends `#`, which `UnderscoresToCamelCase`
  turns into a trailing `_`. Take `repeated string class = 1; string class_count = 2;`. protoc compares `Class_Count`
  with `ClassCount`, finds no conflict, and writes `getClassCount()`. The emitter compares `ClassCount` with
  `ClassCount` and writes `getClassCount2()`, so the stub does not compile. The same happens for any repeated sibling
  named after one of the nine names (`all_fields`, `unknown_fields`, …).
- **Fix:** derive the sibling's camel name with the same `_` rule `accessor_name` applies to the field. Add the
  `("class_count", &["class"], "ClassCount")` row to `names_test.rs:165`.

### [SHOULD] The Java golden is compiled by nothing, and the milestone says the goldens are "checked for syntax"
`docs/milestones/M9.md:112`.

Here is where each golden stands at this tip:
- **TypeScript:** the golden, `ts-keys` and `usage_check.ts` are copied into `sdks/ts/checks/.gen` and type-checked
  against the built SDK, with `@ts-expect-error` enforced by tsc's TS2578. `checks/golden.test.ts` drives the golden
  through a real client against a scripted node (`run.mjs:13-15`, `ready-ts`). This is subject to the protoc finding above.
- **Python:** the golden itself is used. `test_golden.py` copies it beside a `protoc --python_out` module, imports it
  and checks op kinds, policy and errors. `test_runtime_range.py` hand-edits its range. `build-fixtures.sh` copies it
  into `fixtures/generated`, which `mypy` reads (`mypy_path`) and the matrix fixtures import.
- **Rust:** the golden *file* is not compiled. `ostrel-contract-fixtures/build.rs` compiles the same emitter's output
  for the same contract with `rust_messages_path=pb` instead of `crate::pb`, and the billing stub through the hook.
- **Java:** nothing compiles the golden, and no CI job checks its syntax either. `grep golden` in `justfile` and the
  workflows finds nothing for Java. "Checked for syntax" is not true of any automated check.

Leaving 9c unticked is correct. Say in the PR that the Java emitter's output has never been through `javac` in CI. Both
MUSTs above are Java findings that a compile would have caught.

### [SHOULD] `tests/ts-check/check.sh` and its hand-written `surface/index.d.ts` are now an orphan duplicate, and ADR 0955 describes them as the check
`crates/ostrel-codegen/tests/ts-check/*`, `docs/adr/0955-…md:18`.

- `check.sh` is run by nothing: `grep check.sh` in `justfile` and `.github` finds nothing. It type-checks the golden
  against a declaration written by hand, which can drift from `@naharoo/ostrel-sdk` without anyone noticing.
  `usage_check.ts:1` still says "Written against … the surface in `surface/index.d.ts`", even though the real check
  (`sdks/ts/checks/generate.mjs:57-60`) compiles the same file against the real SDK.
- ADR 0955 still says the check runs "against a *declaration of this surface written for the check*, not against the
  SDK, which is not yet built", and that `check.sh` is the committed check. That is false at this tip.
- **Fix:** delete `check.sh` and `surface/` (or keep the declaration only if something compiles it against the SDK).
  Correct the `usage_check.ts` header and ADR 0955 to name `sdks/ts/checks/run.mjs`.

### [SHOULD] `protoc_rules.rs` has no negative test, and real protoc sees only some of `proto/` in CI
`crates/ostrel-proto/tests/protoc_rules.rs:76-148`.

- **Can it pass while real protoc refuses?** Yes, by design. The header says so honestly (lines 5-7). It re-implements
  two rules over protox's output, so any other protoc-only refusal passes.
- **Can the checker itself fail?** Not under any committed test. No test feeds it a proto that violates a rule. Changing
  line 92's `<` to `<=` (a field at a range's exclusive end would then be reported falsely, so that mutation would fail
  the test) is caught. But removing the `reserved_name` branch (79-88), or changing the enum check's `<=` to `<`
  (124), passes, because no proto in the tree has a violation. Only master's `Identity` (`reserved "attributes"` beside
  `attributes = 4`, fixed in `0dd407650`) ever exercised it, and that was not as a test.
- **Real-protoc coverage in CI:** `gateway.proto` (python `generate-wire.sh --check`), `examples/acme/orders` and
  `ostrel/options.proto` (python and ts), and the codegen `keys.proto` fixture (ts). Never seen by real protoc:
  `examples/{billing,shipping,passport,broadcast,forms}`, all of `examples-next`, and `ostrel/internal`. The header's
  "Real protoc 28.3 passes proto/ostrel, proto/examples and proto/examples-next" is a manual observation.
- **Fix:** add a unit test that builds a `DescriptorProto` and an `EnumDescriptorProto` with a reserved name, a reserved
  number at each boundary (message exclusive end, enum inclusive end), and the accepted neighbours. Better still, run
  the pinned protoc once over every file in `proto/` in a job that already installs it (`ready-python` or e2e), which
  closes the class.

### [SHOULD] The Python emitter silences unused parameters with `let _ =`
`crates/ostrel-codegen/src/python/mod.rs:389` (`let _ = contract;` in `declared_errors`) and `:477` (`let _ = key;` in `key_check`).

Both parameters are dead. `let _ =` exists only to defeat the unused-variable lint, which goes against the repo's
"fix what a lint reports". Remove the parameters and their arguments (`mod.rs:268`, `:395`).

### [NOTE] Golden update mode: the single Rust golden cannot fail while it is on, but it is not on anywhere
`crates/ostrel-codegen/tests/golden.rs:36-41`, `136-160`.

- **Rust single golden:** with `OSTREL_UPDATE_GOLDEN` set, the test writes the golden and then compares it to what it
  just wrote, so it always passes. `grep UPDATE_GOLDEN` across `justfile`, `.github`, `*.toml`, `*.sh` and
  `.rust-agent.env` finds nothing that sets it, so CI is safe.
- **Directory goldens (java, ts, ts-keys, python):** the orphan check (`golden_names == names`, 152-158) still runs in
  update mode. Update does not delete orphans, so a stale golden fails even then.
- **No orphan check for the single Rust golden:** a stray file at the top of `tests/golden/` would never be compared.
  The Rust descriptor file (`files[1]`) is checked only for the hash and a length bound (`58-74`); it is compiled in
  `contract-fixtures` and compared in the hook tests.
- **Optional hardening:** fail if the variable is set while `CI` is set.

### [NOTE] Some tests check only that generation succeeds
- `python/mod_test.rs:211-226` claims a dashed path "is an identifier once the generator has made it one" but asserts
  only `is_ok()`. It never checks the written import (`from acme.my_dir.v1 import orders_pb2`). `names_test.rs:4-26`
  does test the `-` to `_` mapping directly, so the logic is covered, but the test name claims more than its body checks.
- `python/mod_test.rs:229-240` (keyword file name), `java/mod_test.rs:893-921` (accepted packages) and
  `rust/mod_test.rs:864,935,1859` are the accepted direction of a refusal, where `is_ok()` is the point. They are acceptable.

### [NOTE] Misnamed test
`crates/ostrel-codegen/src/plugin_test.rs:204`: `a_typescript_request_with_an_import_extension_that_is_none_is_refused_in_the_response`
asserts that `.mjs` is refused. `none` is a valid value.

### [NOTE] Stale paths and defaults in docs
- `docs/adr/0081-…md:48` (edited on this branch) and `sdks/conformance/vocabulary.md:133` still cite
  `crates/ostrel-codegen/contracts/…`. The contracts are in `proto/examples` (ADR 0910).
- The `crates/ostrel-contract-fixtures/build.rs:14-15` doc says "The example contracts live with the generator".
- `docs/milestones/M9.md:111` gives the `python_package` default as "the proto package". ADR 0950 and spec §30.8
  (line 250) make it an optional root prefix, empty by default.

### [NOTE] Small consistency points
- **Rust vector test:** `ostrel-sdk/src/runtime_range_test.rs:224` checks only that the vectors are not empty. The
  TypeScript (`runtime.test.ts`) and Python (`test_runtime_range.py:20`) tests pin 85. I counted 85 cases in
  `sdks/conformance/vectors/runtime-range.json`, all with `required`, `runtime` and `expected`, which matches ADR 0953.
- **Hook error text:** `service_generator/mod.rs:43` reports a descriptor set that does not *decode* as "does not
  link". Its test (`mod_test.rs:240-248`) feeds `[0xff, 0xff]`.
- **Weak `@ts-expect-error`:** `usage_check.ts:27` covers a whole one-line statement, so any error on that line
  satisfies it. For example, an arity change to `sdk.declared` would keep the check green while the intended "undeclared
  error is refused" stopped being tested. Put the undeclared literal on its own line under the directive.

## Categories with nothing to report
- **Deterministic tests:** the codegen tests are pure, apart from `tempfile::tempdir()` in
  `service_generator/mod_test.rs:252`, which is per-test and fine. `golden.rs` only reads an env var. `check.sh` uses
  `mktemp -d`. There are no sleeps, clocks or ports.
- **Glossary:** no banned synonym in `crates/ostrel-codegen/{src,tests}`, `crates/ostrel-contract-fixtures`,
  `proto/examples*`, ADRs 0950-0957 or `protoc_rules.rs`.
- **Ephemeral references:** no § numbers, ADR or milestone numbers, or line numbers in code comments in my area.
- **Checks I verified and found sound:**
  - TypeScript `protoCamelCase`, the `$` escape and the unescaped oneof case match `@bufbuild/protobuf`
    `registry.js:686-688` and `reflect/names.js:95-109`.
  - The Java nine forbidden names match v28.3 `names.cc:57-81`.
  - The repeated-sibling rule, including maps (repeated in protoc), matches `context.cc:47-85`, apart from the `_` case above.
  - The Python `_pb2` module path (`-` to `_`) matches protoc's Python generator.
  - The refused and accepted directions are both tested for Python identifiers and keywords, Java packages and keywords,
    and the TS `then`/`constructor` names.
  - `proto/` change: `Identity` no longer reserves `"attributes"` beside `attributes = 4`; `options.proto`
    `java_package` is now `io.github.naharoo.ostrel.options`. Both files are now symlinks into
    `crates/ostrel-gateway-proto/proto`, and the only content differences from master are those two lines.

## Could not check
- I could not run protoc (not installed) or cargo, so no claim was checked by executing the generator or protoc-java.
  The two protoc-java defects come from the v28.3 source, not from a run.
- Whether `ubuntu-latest` ships a protoc (the third MUST).
- The Java SDK side of ADR 0953 (`Runtime.require`, `IncompatibleRuntimeException`). Java is not merged.
- **Read in full:** `tests/golden.rs`, `tests/growth.rs`, `tests/ts-check/check.sh`, `usage_check.ts`,
  `protoc_rules.rs`, `service_generator/{mod,mod_test}.rs`, `java/names.rs`, `python/names.rs`, `ts/names.rs`,
  `keywords.rs`, `base64.rs`, `contract-fixtures/build.rs` and `Cargo.toml`, ADRs 0951/0953/0954, the spec §30 diff,
  `sdks/ts/checks/{generate.mjs,run.mjs,golden.test.ts,tsconfig.json}`, `sdks/python/scripts/build-fixtures.sh`, `ready.sh`.
- **Skimmed:** `java/mod.rs` (package hiding, key emptiness, descriptor class), `python/mod.rs` (module-path check, key
  terms, dead params), `ts/mod.rs` (op declaration, key terms), `contract.rs` (`FieldPlace`, `source_file_of`),
  `plugin.rs` and `plugin_test.rs`, `java/names_test.rs`, `python/names_test.rs`, `python/mod_test.rs` refusal blocks,
  `naming_test.rs` test list, `parameters.rs` errors, `test_golden.py`, `test_runtime_range.py`, `runtime.test.ts`,
  `runtime_range_test.rs` vector test, the CI workflow, M9.md 9c.
- **Not read:** the golden files line by line, `rust/mod.rs` and `rust/mod_test.rs` beyond the `REQUIRED_RUNTIME` and
  `is_ok` lines, ADRs 0950/0952/0955 (beyond line 18)/0956/0957 in full, `proto/examples*` contents.
