# 0900. M9, the polyglot SDKs, is eight work packages on one branch, and the first lays the ground the others stand on

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §31](../spec/31-milestones.md) names M9's scope: a protocol conformance harness no language owns, the codegen plugin dispatching on language, a Java, a TypeScript and a Python runtime each doing what the Rust SDK does, a test kit per language, four packages published under one version, and the cross-language and mixed-version matrix. The Rust SDK is some 13 000 lines of production code and 33 000 lines of tests; each port is a body of work of the size of M5 to M7. M8 was delivered as one pull request of work packages built in stages on one integration branch, the full gate once per package on its tip ([ADR 0095](0095-a-work-package-built-in-stages-on-one-branch.md)).

## Decision

M9 is delivered the same way: one pull request, the integration branch `wp/m9`, eight work packages. 9a Foundations (the decisions of ADRs 0900 to 0919, the spec amendments, the plan, the skeletons of `sdks/`, the per-language gates and CI jobs, `ostrel dev --data-bind`, the example contracts moved to `proto/examples/`); 9b the conformance harness and the fixes the Rust run finds; 9c the codegen dispatch and the Java, TypeScript and Python emitters; 9d, 9e and 9f the three runtimes with their test kits and conformance drivers; 9g the cross-language matrix, the support window across versions, the acceptance clauses and `examples/m9`; 9h publishing. 9a is the only package the others wait for; 9b, 9c and 9h run beside each other once it is merged, and 9d to 9f need 9b's scenarios and their own language's emitter. [`docs/milestones/M9.md`](https://github.com/naharoo/ostrel/blob/74220eb99/docs/milestones/M9.md) is the plan, with a checkbox per package.

The package that first needs a decision records it; 9a records the ones that cut across packages (the names, the floors, the gates, the version line, what is published and how it is proven), and leaves three to the packages that have the facts: how each language fails fast on a stub that needs a newer runtime, the defaults of the codegen parameters, and the transport library of each runtime. ADRs 0900 to 0919 are 9a's; the other packages take the range their brief reserves.

## Consequences

Each package has a brief that fits one agent's context, and the per-language gates ([ADR 0909](0909-each-sdk-language-has-its-own-quality-gate-and-just-ready-stays-the-rust-gate.md)) let 9d to 9f be gated without each paying the Rust gate. The critical path is 9a, 9c, 9f (Python has the riskiest transport), 9g. A package that turns out too large is split in the plan, in the pull request, before work goes on.
