# 1091. The TypeScript example tests are vitest tests of the orders contract in sdks/ts/examples, and the Java ones a source set of the test kit

- Status: Accepted
- Date: 2026-12-21

## Context

Python's example tests live beside the SDK and are deselected from the gate. Java and TypeScript have none, and their gates (`just ready-java`, `just ready-ts`) must not need Docker.

## Decision

- TypeScript: `sdks/ts/examples/orders-caller.test.ts` with its own vitest config, run by `sdks/ts/scripts/example-tests.sh` after `npm run build` and `checks/generate.mjs` (which writes the messages of `acme.orders.v1` and copies the golden stub). The directory is outside `packages/*` so `npm test` and coverage never see it, and outside eslint like `checks/`.
- Java: a source set `example` of `ostrel-testkit` (`src/example/java`), compiled with the golden stubs of `acme.orders.v1` and the messages protoc writes from the example proto, and a Gradle task `:ostrel-testkit:exampleTests` outside `check`.
- Both mirror the Python suite: a contract pushed twice, a call to an op never pushed, a pushed op with no responder, a request the contract cannot key, the status and the cancel of a call the node never saw, and a client that names its id. A responder is not part of them: neither kit wires one.

## Consequences

The suites measure the kit the way an example does, through its documented start, push and call. The TypeScript kit's `responder()` and the Java kit's lack of one remain untested here.
