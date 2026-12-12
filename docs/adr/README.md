# Architecture Decision Records

This directory records every product and implementation decision for Ostrel that the code and spec must follow. Each Architecture Decision Record (ADR) states one decision, the context that forced it and its consequences.

## Format

ADRs use a lightweight MADR format; copy [template.md](template.md):

- `# NNNN. Title`
- `- Status: Accepted | Proposed | Superseded by [NNNN](…) | Amended by [NNNN](…)`
- `- Date: YYYY-MM-DD`
- `## Context`, `## Decision`, `## Consequences`, and optionally `## Alternatives considered`.

File names are `NNNN-kebab-case-title.md`.

## Rules

- **Numbers** are four digits, assigned sequentially and never reused, even for rejected or withdrawn ADRs.
- **One decision per ADR** from ADR 0020 onward.
- **Merging accepts.** The pull request that adds an ADR is its approval: the author writes `Accepted` in that pull request, and merging it makes the ADR accepted, so no later pull request is needed to change its status. A reviewer who rejects the decision rejects the pull request. `Proposed` is only for an ADR that must stay open after its pull request merges, and its Context says why.
- **Accepted ADRs are immutable.** The only allowed edit is appending an "Amended by" or "Superseded by" note to the Status line. To change a decision, write a new ADR that amends or supersedes it and link both ways.
- **Founding ADRs 0001–0019** migrate the former product-owner decisions ledger (`DECISIONS.md`), one ADR per ledger section. They preserve the ledger item numbers L1–L138. These L-numbers are immutable identifiers referenced from the spec (for example "L67" or "L32/L33"); never renumber, reuse or drop them.
- **Implementation-time choices** — where the spec is silent or marks something as a spec default [SD] — are recorded by implementers as new ADRs.

## Index

| No. | Title | Status |
| --- | --- | --- |
| [0001](0001-product-scope.md) | Product scope (L1–L6) | Accepted |
| [0002](0002-ubiquitous-language.md) | Ubiquitous language (L7–L12) | Accepted |
| [0003](0003-idl-and-contracts.md) | IDL and contracts (L13–L26) | Accepted |
| [0004](0004-delivery-outcomes-retries.md) | Delivery, outcomes and retries (L27–L37) | Accepted; amended by 0033, 0036 |
| [0005](0005-deduplication.md) | Deduplication (L38–L46) | Accepted |
| [0006](0006-broadcast.md) | Broadcast (L47–L55) | Accepted; amended by 0039 |
| [0007](0007-streaming.md) | Streaming (L56–L64) | Accepted |
| [0008](0008-cancellation.md) | Cancellation (L65–L70) | Accepted; amended by 0034 |
| [0009](0009-clustering-and-backend.md) | Clustering and Backend (L71–L81) | Accepted |
| [0010](0010-configuration-layers.md) | Configuration layers (L82–L85) | Accepted |
| [0011](0011-edge-transports.md) | Edge transports (L86–L90) | Accepted |
| [0012](0012-authentication-and-authorization.md) | Authentication and authorization (L91–L105) | Accepted |
| [0013](0013-quotas-and-capacity.md) | Quotas and capacity (L106–L110) | Accepted |
| [0014](0014-sdk-design.md) | SDK design (L111–L119) | Accepted |
| [0015](0015-deployment-and-binary.md) | Deployment and binary (L120–L126) | Accepted |
| [0016](0016-control-plane.md) | Control plane (L127–L128) | Accepted |
| [0017](0017-observability.md) | Observability (L129–L130) | Accepted; amended by 0035 |
| [0018](0018-payloads-at-rest.md) | Payloads at rest (L131–L136) | Accepted |
| [0019](0019-milestones.md) | Milestones (L137–L138) | Accepted. Amended by [0133](0133-the-roadmap-after-m2-rescoped.md) |
| [0020](0020-documentation-layout.md) | Documentation layout | Accepted |
| [0021](0021-test-driven-development.md) | Test-driven development | Accepted |
| [0022](0022-test-taxonomy-and-layout.md) | Test taxonomy and layout | Accepted |
| [0023](0023-clean-architecture-crate-dependency-rule.md) | Clean Architecture crate dependency rule | Accepted; amended by 0056 |
| [0024](0024-solid-and-dry.md) | SOLID and DRY | Accepted |
| [0025](0025-comment-policy.md) | Comment policy | Accepted |
| [0026](0026-workspace-build-and-toolchain.md) | Workspace, build and toolchain | Accepted. Amended by [0133](0133-the-roadmap-after-m2-rescoped.md) |
| [0027](0027-licensing-and-dependency-policy.md) | Licensing and dependency policy | Accepted |
| [0028](0028-performance-targets.md) | Performance targets | Accepted |
| [0029](0029-redis-cluster-and-multi-region.md) | Redis Cluster and multi-region | Accepted |
| [0030](0030-protobuf-extension-numbers.md) | Protobuf extension numbers | Accepted |
| [0031](0031-broadcast-collect-all-semantics.md) | Broadcast collect policy ALL semantics | Accepted |
| [0032](0032-restart-to-apply-configuration.md) | Restart to apply configuration | Accepted |
| [0033](0033-unavailable-retry-safe-for-at-most-once.md) | UNAVAILABLE is retry-safe for AT_MOST_ONCE | Accepted |
| [0034](0034-stream-caller-disconnect-cancels.md) | Caller disconnect cancels streaming calls | Accepted |
| [0035](0035-auxiliary-metric-labels.md) | Auxiliary metric labels | Accepted |
| [0036](0036-attempt-timeout-retry.md) | Attempt timeout and retry | Accepted |
| [0037](0037-stop-grace-default-unset.md) | `stop_grace` is unset by default | Accepted |
| [0038](0038-attach-and-cancel-by-creating-client.md) | Attach and cancel by the creating client | Accepted. Amended by [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md) |
| [0039](0039-cancelled-broadcast-outcome.md) | Outcome of a cancelled Broadcast call | Accepted |
| [0040](0040-delivery-workflow.md) | Delivery workflow | Accepted. Amended by 0095 |
| [0041](0041-protobuf-compilation-and-internal-records.md) | Protobuf compilation and internal records | Accepted |
| [0042](0042-identifier-and-value-formats.md) | Identifier and value formats | Accepted |
| [0043](0043-config-yaml-parsing-and-schema-interpretation.md) | Config YAML parsing and schema interpretation | Accepted; durations superseded by 0049; mirrored enums amended by 0054; secret resolution amended by 0056 |
| [0044](0044-cel-library-and-compile-time-checking.md) | CEL library and compile-time checking | Accepted; amended by 0056 |
| [0045](0045-descriptor-canonicalisation.md) | Descriptor canonicalisation | Accepted |
| [0046](0046-backend-port-types.md) | Backend port types | Accepted; amended by 0052, 0055, 0066 |
| [0047](0047-config-structural-validation.md) | Config structural validation | Accepted; amended by 0054, 0201 |
| [0048](0048-op-policy-model-layer-merge-and-caps.md) | Op Policy model, layer merge and caps | Accepted; amended by 0054, 0056 and 0057 |
| [0049](0049-ostrel-duration-grammar.md) | Ostrel duration grammar | Accepted; amended by 0056 |
| [0050](0050-conformance-harness-and-fault-injection.md) | Conformance harness and fault injection | Accepted; amended by 0052 |
| [0051](0051-client-auth-tokens-and-keys.md) | Client auth: tokens, keys and federation | Accepted |
| [0052](0052-contracts-nodes-and-membership-in-the-backend.md) | Contracts, nodes and membership in the Backend | Accepted |
| [0053](0053-redis-adapter-foundation.md) | Redis adapter foundation | Accepted; amended by 0058, 0065 |
| [0054](0054-typed-config-values-and-config-on-proto.md) | Typed config values, and `ostrel-config` on `ostrel-proto` | Accepted |
| [0055](0055-admission-dispatch-and-claim-in-the-backend.md) | Admission, dispatch and claim in the Backend | Accepted; amended by 0059, 0066 |
| [0056](0056-config-value-types-after-the-config-audit.md) | Config value types after the config audit | Accepted |
| [0057](0057-cluster-policy-problems-and-never-empty-error-lists.md) | Cluster policy problems, never-empty error lists and caps on unlimited values | Accepted |
| [0058](0058-redis-contracts-nodes-and-membership.md) | Redis contracts, nodes and membership | Accepted; amended by 0069 |
| [0059](0059-completion-resolution-progress-and-cancel-in-the-backend.md) | Completion, resolution, progress and cancel in the Backend | Accepted; amended by 0066 |
| [0060](0060-semantic-rules.md) | Semantic rules: what they judge, where they point and how they report | Accepted |
| [0061](0061-breaking-change-check-and-responder-compatibility.md) | Breaking-change check and responder compatibility | Accepted |
| [0062](0062-authorization-decisions-and-tenant-resolution.md) | Authorization decisions and tenant resolution | Accepted |
| [0063](0063-oauth-routes-on-data-listeners.md) | OAuth routes on data listeners | Accepted |
| [0064](0064-redis-admission-dispatch-and-claim.md) | Redis admission, dispatch and claim | Accepted; amended by 0067, 0066 |
| [0065](0065-redis-tls.md) | Redis TLS | Accepted |
| [0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md) | Expiry, sweeping, results and notifications in the Backend | Accepted; amended by 0069 |
| [0067](0067-redis-completion-resolution-progress-and-cancel.md) | Redis completion, resolution, progress and cancel | Accepted; amended by 0069 |
| [0068](0068-contract-push-pipeline-revisions-and-schema-validation.md) | Contract push pipeline, revision distribution and schema validation | Accepted |
| [0069](0069-redis-expiry-sweeping-results-notifications-and-calls.md) | Redis expiry, sweeping, results, notifications and calls | Accepted; amended by 0073 |
| [0070](0070-core-admission-and-its-local-backend-fake.md) | Core admission: its local Backend fake and the choices the spec leaves open | Accepted |
| [0071](0071-minimal-control-port-contract-check-and-push.md) | Minimal control port: contract check and push | Accepted; amends 0068; amended by 0073 |
| [0072](0072-one-home-for-the-backends-shared-rules.md) | One home for the Backends' shared rules | Accepted |
| [0073](0073-hardening-after-the-review-of-the-merged-m1-code.md) | Hardening after the review of the merged core, control and Redis code | Accepted; amends 0069 and 0071 |
| [0074](0074-core-dispatch-and-group-selection.md) | Core dispatch: group selection, pre-claim outcomes and the reaper-driven path | Accepted |
| [0075](0075-core-responder-sessions-and-completion.md) | Core responder sessions: registration, credits and the result a responder reports | Accepted |
| [0076](0076-core-attachments-deadlines-cancel-and-stopping.md) | Core attachments, the call deadline, cancel and the bound on a stop | Accepted |
| [0077](0077-core-reapers-sweepers-and-the-node-lease.md) | Core reapers, sweepers, the node lease and the housekeeping loops | Accepted |
| [0078](0078-grpc-edge-for-callers.md) | The gRPC edge for callers: frames, statuses and the shape of the Gateway service | Accepted |
| [0079](0079-grpc-edge-for-responders.md) | The gRPC edge for responders: the Session, its identity and what a claim can carry | Accepted. Amended by [0123](0123-an-attempt-that-reports-no-progress-is-stopped-like-one-that-outlives-its-timeout-and-a-party-keeps-waiting-for-an-attempt-a-timer-stopped.md) and [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md) and [0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md) and [0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md) and [0235](0235-the-initial-grant-has-a-byte-side-and-bytes-are-always-part-of-a-grant.md) and [0237](0237-a-node-reads-the-protocol-and-the-capabilities-of-its-clients-and-gates-only-streams.md) |
| [0080](0080-rust-sdk-caller-runtime.md) | The Rust SDK's caller runtime: what it never resubmits, and the waits it makes | Accepted. Amended by [0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md), [0151](0151-a-call-with-a-key-is-submitted-again-after-a-break-before-acceptance-at-most-four-times-within-the-callers-timeout.md) |
| [0081](0081-rust-codegen-protoc-gen-ostrel.md) | Rust codegen: what `protoc-gen-ostrel` writes, and what it refuses | Accepted. Amended by [0137](0137-the-detail-codes-live-in-ostrel-proto-and-an-op-id-or-content-hash-literal-is-checked-at-build-time.md), [0149](0149-a-generated-client-is-built-infallibly-from-checked-literals.md) |
| [0082](0082-the-binary-and-what-a-node-does-to-start-and-to-stop.md) | The binary: its subcommands, what a node does to start and to stop, and what it refuses | Accepted. Amended by [0092](0092-contract-answers-config-check-no-secrets-and-the-reach-of-the-dev-scan.md) |
| [0083](0083-sdk-interruptions-for-unsent-calls-and-unreadable-results.md) | SDK interruptions for a call it never sent and a result it cannot read | Accepted |
| [0084](0084-rust-sdk-responder-runtime-and-handler-trait.md) | The Rust SDK's responder runtime and the handler trait: what a responder promises, and what it never says | Accepted. Amended by [0087](0087-one-session-for-every-contract-a-responder-serves.md) and [0093](0093-responder-runtime-a-token-fetch-that-never-answers-and-an-unauthenticated-that-repeats.md) |
| [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) | Observability in M1: what is measured, what is logged, and what waits | Accepted. Amended by [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md), [0190](0190-span-ids-are-stored-on-the-call-and-on-each-attempt-the-node-draws-them-and-the-backend-keeps-the-first.md) |
| [0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md) | `ostrel dev`: a deliberate hole that no config can open | Accepted. Amended by [0092](0092-contract-answers-config-check-no-secrets-and-the-reach-of-the-dev-scan.md) |
| [0087](0087-one-session-for-every-contract-a-responder-serves.md) | One Session for every contract a responder serves | Accepted. Amended by [0211](0211-a-registration-declares-its-own-labels-in-its-register.md), [0139](0139-the-node-serves-one-op-in-two-registrations-of-one-session.md), [0156](0156-a-responder-serves-an-invocation-by-the-registration-it-names-and-fails-the-attempt-of-one-it-cannot-place.md) |
| 0088 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0089](0089-testkit-an-embedded-node-a-test-starts-and-drops.md) | Testkit: an embedded node a test starts and drops, on its own clock and ports | Accepted. Amended by [0091](0091-an-embedded-dev-node-refuses-a-public-bind-itself.md) and [0111](0111-the-node-that-admits-a-call-dispatches-it-and-the-watchdog-is-for-the-node-that-died.md) |
| [0090](0090-a-draining-node-keeps-its-housekeeping-until-its-connections-are-gone.md) | A draining node keeps its housekeeping until its connections are gone | Accepted |
| [0091](0091-an-embedded-dev-node-refuses-a-public-bind-itself.md) | An embedded dev node refuses a public bind itself | Accepted |
| [0092](0092-contract-answers-config-check-no-secrets-and-the-reach-of-the-dev-scan.md) | Contract answers, `config check --no-secrets` and the reach of the dev containment scan | Accepted |
| [0093](0093-responder-runtime-a-token-fetch-that-never-answers-and-an-unauthenticated-that-repeats.md) | The responder runtime: a token fetch that never answers, and an `UNAUTHENTICATED` that repeats | Accepted. Amends [0084](0084-rust-sdk-responder-runtime-and-handler-trait.md) |
| [0094](0094-the-end-to-end-harness-node-processes-on-redis-in-one-test-binary.md) | The end-to-end harness: node processes on Redis, in one test binary | Accepted. Amended by [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md) |
| [0095](0095-a-work-package-built-in-stages-on-one-branch.md) | A work package built in stages on one branch | Accepted. Amends 0040 |
| [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md) | The end-to-end harness: a manual clock, typed config, and the frames a scenario writes | Accepted. Amends [0094](0094-the-end-to-end-harness-node-processes-on-redis-in-one-test-binary.md). Amended by [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md), [0132](0132-under-an-injected-clock-a-script-runs-at-the-latest-time-any-script-of-its-prefix-was-given.md) |
| [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) | A transition says what it made, and a registration names its owner | Accepted. Amends [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md). Amended by [0102](0102-a-call-waits-for-a-responder-by-a-wait-entry-the-backend-expires-and-never-decides.md), [0172](0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md) |
| [0098](0098-dedup-records-are-claimed-by-admit-and-settled-by-the-call-that-owns-them.md) | Dedup Records are claimed by `admit` and settled by the call that owns them | Accepted |
| [0099](0099-what-the-first-milestones-calls-scenarios-pin-where-the-spec-says-two-things.md) | What the call scenarios pin where the spec says two things | Accepted. Amended by [0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md) |
| [0100](0100-what-the-cancel-attach-and-responder-scenarios-pin-where-the-spec-is-silent-or-a-node-did-not-follow-it.md) | What the cancel, attach and responder scenarios pin where the spec is silent, and the two places a node did not follow it | Accepted |
| [0101](0101-quotas-are-checked-by-admit-and-a-slot-is-a-call-that-is-not-terminal.md) | Quotas are checked by `admit`, and a slot is a call that is not terminal | Accepted |
| [0102](0102-a-call-waits-for-a-responder-by-a-wait-entry-the-backend-expires-and-never-decides.md) | A call waits for a responder by a `Wait` entry the Backend expires and never decides | Accepted. Amends [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) |
| [0103](0103-what-the-cluster-and-operations-scenarios-pin-where-the-spec-is-silent-and-the-places-a-node-does-not-follow-it.md) | What the cluster and operations scenarios pin where the spec is silent, and the places a node does not follow it | Accepted. Amended by [0114](0114-the-node-retries-an-admission-as-the-calls-retry-rule-says-where-the-policy-retries-throttled-or-unavailable.md) |
| [0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md) | How the Backend applies retries, redelivery and stopping attempts | Accepted. Amended by [0116](0116-a-failure-of-an-unclaimed-attempt-names-the-attempt-it-is-for-and-the-backend-applies-it-once-before-the-deadline.md) |
| [0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md) | Group concurrency is a set of running attempts, counted at the claim | Accepted |
| [0108](0108-a-broadcast-is-a-call-of-branches-each-a-unicast-call-and-the-backend-counts-its-collect-policy.md) | A Broadcast is a call of branches, each a unicast call, and the Backend counts its Collect Policy | Accepted. Amended by [0120](0120-a-broadcast-goes-to-every-group-with-a-live-registration-is-read-as-finished-once-decided-and-is-served.md) |
| [0109](0109-a-cancel-by-key-is-the-cancel-of-the-call-a-record-names-and-the-event-stream-of-a-node-is-the-one-the-port-has.md) | A cancel by key is the cancel of the call a record names, and the event stream of a node is the one the port has | Accepted |
| [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md) | An advance of the manual clock reaches every node before the harness returns | Accepted. Amends [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md). Amended by [0131](0131-a-node-moves-its-own-clock-before-the-time-its-scripts-hand-the-backend.md) |
| [0111](0111-the-node-that-admits-a-call-dispatches-it-and-the-watchdog-is-for-the-node-that-died.md) | The node that admits a call dispatches it, and the watchdog is for the node that died | Accepted. Amends [0089](0089-testkit-an-embedded-node-a-test-starts-and-drops.md) |
| [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md) | The core reads, writes and scopes an idempotency key, and answers a duplicate from what `admit` says | Accepted. Amends [0038](0038-attach-and-cancel-by-creating-client.md). Amended by [0136](0136-a-not_found-of-a-cancel-by-key-does-not-say-that-the-call-has-ended.md), [0212](0212-a-caller-that-joins-a-call-is-told-the-values-of-that-call.md) |
| [0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md) | The retry decision is one pure rule, and an at-least-once attempt is redelivered where its lease ends | Accepted. Amended by [0187](0187-the-backoff-draw-of-a-node-is-injected-into-everything-that-ends-an-attempt.md) and [0222](0222-the-node-that-ends-an-attempt-with-a-retry-times-it-on-the-clock-port-and-the-reaper-stays-what-guarantees-it.md) |
| [0114](0114-the-node-retries-an-admission-as-the-calls-retry-rule-says-where-the-policy-retries-throttled-or-unavailable.md) | The node retries an admission as the call's retry rule says where the policy retries THROTTLED or UNAVAILABLE | Accepted. Amends [0103](0103-what-the-cluster-and-operations-scenarios-pin-where-the-spec-is-silent-and-the-places-a-node-does-not-follow-it.md) |
| [0115](0115-a-call-waits-for-a-responder-where-the-dispatch-finds-no-group-and-a-registration-dispatches-what-waits-for-its-op.md) | A call waits for a responder where the dispatch finds no group, and a registration dispatches what waits for its op | Accepted. Amended by [0119](0119-selection-weighs-a-groups-room-a-foreign-resume-is-refused-and-a-session-takes-over-only-the-attempts-of-its-registrations.md) in the selection of a group, and by [0159](0159-the-admitting-node-of-a-waiting-call-holds-a-waiter-and-keeps-its-wait-entry-as-a-liveness-lease.md) in who drives the wait of a call delivered at most once |
| [0116](0116-a-failure-of-an-unclaimed-attempt-names-the-attempt-it-is-for-and-the-backend-applies-it-once-before-the-deadline.md) | A failure of an unclaimed attempt names the attempt it is for, and the Backend applies it once, before the deadline | Accepted. Amends [0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md) |
| [0117](0117-quotas-are-the-clusters-and-the-ops-own-held-exactly-by-the-backend-or-for-their-share-by-each-node.md) | Quotas are the cluster's and the op's own, held exactly by the Backend or for their share by each node | Accepted. Amended by [0121](0121-a-nodes-local-quota-bookkeeping-is-bounded-work-beside-an-admission-and-a-timeout-is-whole-milliseconds.md) (the bound on the local bookkeeping) |
| [0118](0118-the-passes-a-nodes-reapers-and-sweepers-make-are-counted.md) | The passes a node's reapers and sweepers make are counted | Accepted |
| [0119](0119-selection-weighs-a-groups-room-a-foreign-resume-is-refused-and-a-session-takes-over-only-the-attempts-of-its-registrations.md) | Selection weighs a group's room, a foreign resume is refused, and a Session takes over only the attempts of its registrations | Accepted. Amends [0115](0115-a-call-waits-for-a-responder-where-the-dispatch-finds-no-group-and-a-registration-dispatches-what-waits-for-its-op.md) (selection of a group) and [0117](0117-quotas-are-the-clusters-and-the-ops-own-held-exactly-by-the-backend-or-for-their-share-by-each-node.md) (the claim and the limit) |
| [0120](0120-a-broadcast-goes-to-every-group-with-a-live-registration-is-read-as-finished-once-decided-and-is-served.md) | A Broadcast goes to every group with a live registration, is read as finished once decided, and is served | Accepted. Amends [0108](0108-a-broadcast-is-a-call-of-branches-each-a-unicast-call-and-the-backend-counts-its-collect-policy.md) |
| [0121](0121-a-nodes-local-quota-bookkeeping-is-bounded-work-beside-an-admission-and-a-timeout-is-whole-milliseconds.md) | A node's local quota bookkeeping is bounded work beside an admission, and a call's timeout is whole milliseconds | Accepted. Amends [0117](0117-quotas-are-the-clusters-and-the-ops-own-held-exactly-by-the-backend-or-for-their-share-by-each-node.md) in how a node's local quota bookkeeping is bounded |
| [0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md) | A party is answered the pending outcome of a stopping call once, and a winning result of the stopping attempt is the outcome of the call | Accepted. Amends [0099](0099-what-the-first-milestones-calls-scenarios-pin-where-the-spec-says-two-things.md). Amended by [0126](0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md) |
| [0123](0123-an-attempt-that-reports-no-progress-is-stopped-like-one-that-outlives-its-timeout-and-a-party-keeps-waiting-for-an-attempt-a-timer-stopped.md) | An attempt that reports no progress is stopped like one that outlives its timeout, and a party keeps waiting for an attempt a timer stopped | Accepted. Amends [0079](0079-grpc-edge-for-responders.md) |
| [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md) | A claimed invocation carries the tenant, declared errors, progress interval and attempt deadline of its call | Accepted. Amends [0079](0079-grpc-edge-for-responders.md). Amended by [0138](0138-an-invocation-carries-the-types-of-the-revision-its-call-was-admitted-under-and-none-where-the-node-cannot-read-them.md) and [0210](0210-an-attempt-is-stopped-by-the-time-its-node-says-it-has-left-counted-on-the-responders-monotonic-clock.md) |
| [0126](0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md) | The call deadline ends the yielding of a timer's pending outcome, and a cancel at or after it replaces nothing | Accepted. Amends [0122](0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md). Amended by [0198](0198-at-the-call-deadline-the-pending-end-of-another-attempt-that-no-responder-produced-becomes-deadline-exceeded-and-a-produced-result-stays.md) |
| [0128](0128-an-attempt-records-the-client-it-was-claimed-for-and-only-a-registration-of-that-client-rehomes-it.md) | An attempt records the client it was claimed for, and only a registration of that client rehomes it | `AttemptRecord::client_id` is set at the claim; `progress` rehomes an attempt only for a registration of that client; an attempt with no recorded owner is held by its own Session only. |
| [0129](0129-a-quorum-the-membership-snapshot-cannot-reach-ends-the-broadcast-incomplete-at-dispatch.md) | A quorum the membership snapshot cannot reach ends the Broadcast INCOMPLETE at dispatch | Accepted. A `QUORUM(n)` Broadcast with fewer than `n` live groups ends `INCOMPLETE`, executed `NO`, with no branch, at dispatch; with no group the no-group rule outranks |
| [0130](0130-the-retries-a-broadcast-spent-finding-a-group-count-against-every-one-of-its-branches.md) | The retries a Broadcast spent finding a group count against every one of its branches | Accepted |
| [0131](0131-a-node-moves-its-own-clock-before-the-time-its-scripts-hand-the-backend.md) | A node moves its own clock before the time its scripts hand the Backend | Accepted. Amends [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md) |
| [0132](0132-under-an-injected-clock-a-script-runs-at-the-latest-time-any-script-of-its-prefix-was-given.md) | Under an injected clock a script runs at the latest time any script of its prefix was given | Accepted. Amends [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md) |
| [0133](0133-the-roadmap-after-m2-rescoped.md) | The roadmap after M2, rescoped | Accepted. Amends [0019](0019-milestones.md) and [0026](0026-workspace-build-and-toolchain.md) |
| [0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md) | The wire changes of the reliability milestone are made once | Accepted. Amends [0079](0079-grpc-edge-for-responders.md), [0080](0080-rust-sdk-caller-runtime.md) |
| [0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md) | A Drain is answered by a Drained frame on a Session that lists drain_ack | Accepted. Amends [0079](0079-grpc-edge-for-responders.md). Amended by [0140](0140-a-drain-claims-nothing-more-for-the-session-and-is-answered-once.md) |
| [0136](0136-a-not_found-of-a-cancel-by-key-does-not-say-that-the-call-has-ended.md) | A NOT_FOUND of a cancel by key does not say that the call has ended | Accepted. Amends [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md) |
| [0137](0137-the-detail-codes-live-in-ostrel-proto-and-an-op-id-or-content-hash-literal-is-checked-at-build-time.md) | The detail codes live in ostrel-proto, and an op id or content hash literal is checked at build time | Accepted. Amends [0081](0081-rust-codegen-protoc-gen-ostrel.md) |
| [0138](0138-an-invocation-carries-the-types-of-the-revision-its-call-was-admitted-under-and-none-where-the-node-cannot-read-them.md) | An invocation carries the types of the revision its call was admitted under, and none where the node cannot read them | Accepted. Amends [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md) |
| [0139](0139-the-node-serves-one-op-in-two-registrations-of-one-session.md) | The node serves one op in two registrations of one Session | Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md) |
| [0140](0140-a-drain-claims-nothing-more-for-the-session-and-is-answered-once.md) | A drain claims nothing more for the Session and is answered once | Accepted. Amends [0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md) |
| 0141 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0142](0142-a-cancel-by-key-is-served-to-a-caller-that-lists-cancel_by_key-and-its-refusals-are-the-statuses-of-a-cancel-by-call-id.md) | A cancel by key is served to a caller that lists cancel_by_key, and its refusals are the statuses of a cancel by call id | Accepted. Amended by [0171](0171-the-answer-to-a-cancel-carries-the-calls-status-only-for-a-party-the-attach-rule-admits-and-its-state-alone-for-any-other.md) |
| [0143](0143-the-backend-reads-the-results-of-a-broadcasts-branches-as-they-stand-and-announces-the-end-of-each-branch.md) | The Backend reads the results of a Broadcast's branches as they stand and announces the end of each branch | Accepted |
| [0144](0144-a-caller-is-sent-one-branch-frame-for-every-branch-of-a-broadcast-and-then-the-final-frame.md) | A caller is sent one `branch` frame for every branch of a Broadcast, and then the `Final` frame | Accepted |
| [0145](0145-a-caller-that-lists-progress-is-sent-the-latest-report-of-its-call-at-most-one-a-second-on-every-stream-of-it.md) | A caller that lists `progress` is sent the latest report of its call, at most one a second on every stream of it | Accepted |
| [0146](0146-a-report-held-back-by-the-window-is-sent-by-waking-the-stream-when-the-window-opens-which-reads-the-call-once.md) | A report held back by the window is sent by waking the stream when the window opens, which reads the call once | Accepted |
| [0147](0147-a-handler-returns-a-handler-error-which-marks-a-declared-error-retryable-or-carries-its-message-or-reports-its-cancellation.md) | A handler returns a `HandlerError`, which marks a declared error retryable, carries its message, or reports its cancellation | Accepted |
| [0148](0148-an-integer-key-field-is-always-a-key-and-the-call-of-a-header-key-op-takes-the-key-the-caller-gives.md) | An integer key field is always a key, and the call of a header-key op takes the key the caller gives | Accepted |
| [0149](0149-a-generated-client-is-built-infallibly-from-checked-literals.md) | A generated client is built infallibly from checked literals | Accepted. Amends [0081](0081-rust-codegen-protoc-gen-ostrel.md) |
| [0150](0150-a-declared-error-reaches-the-caller-with-its-message-its-retryable-flag-and-the-execution-of-its-outcome.md) | A declared error reaches the caller with its message, its retryable flag and the execution of its outcome | Accepted |
| [0151](0151-a-call-with-a-key-is-submitted-again-after-a-break-before-acceptance-at-most-four-times-within-the-callers-timeout.md) | A call with a key is submitted again after a break before acceptance, at most four times, within the caller's timeout | Accepted. Amends [0080](0080-rust-sdk-caller-runtime.md) |
| [0152](0152-a-caller-counts-missed-keepalives-by-the-interval-its-accepted-frame-names-between-one-second-and-one-hour.md) | A caller counts missed keepalives by the interval its `Accepted` frame names, between one second and one hour | Accepted |
| [0153](0153-a-call-of-a-generated-client-hands-the-reports-of-its-responder-to-the-function-its-caller-gives.md) | A call of a generated client hands the reports of its responder to the function its caller gives | Accepted |
| [0154](0154-a-broadcast-caller-reads-branches-as-a-stream-and-collects-the-decided-call-as-a-result-that-keeps-the-branches.md) | A Broadcast caller reads branches as a stream and collects the decided call as a result that keeps the branches | Accepted |
| [0155](0155-a-responder-waits-for-drained-and-ends-at-once-when-its-session-breaks-with-nothing-in-flight.md) | A responder waits for Drained and ends at once when its Session breaks with nothing in flight | Accepted |
| [0156](0156-a-responder-serves-an-invocation-by-the-registration-it-names-and-fails-the-attempt-of-one-it-cannot-place.md) | A responder serves an invocation by the registration it names and fails the attempt of one it cannot place | Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md) |
| 0157 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| 0158 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0159](0159-the-admitting-node-of-a-waiting-call-holds-a-waiter-and-keeps-its-wait-entry-as-a-liveness-lease.md) | The admitting node of a waiting call holds a waiter and keeps its Wait entry as a liveness lease | Accepted. Amends [0115](0115-a-call-waits-for-a-responder-where-the-dispatch-finds-no-group-and-a-registration-dispatches-what-waits-for-its-op.md) |
| [0160](0160-a-node-holds-waiters-up-to-a-cap-and-a-call-beyond-it-waits-for-the-reaper-alone.md) | A node holds waiters up to a cap, and a call beyond it waits for the reaper alone | Accepted |
| [0161](0161-the-waiters-of-a-node-are-served-by-one-loop-on-membership-notifications-and-a-periodic-pass-and-are-not-handed-over-on-a-drain.md) | The waiters of a node are served by one loop on membership notifications and a periodic pass, and are not handed over on a drain | Accepted |
| 0162 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| 0163 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| 0164 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0165](0165-every-path-that-names-a-call-by-its-id-applies-the-listeners-expose-to-the-calls-op.md) | Every path that names a call by its id applies the listener's expose to the call's op | Accepted |
| [0166](0166-a-node-hears-sigterm-and-sigint-from-before-its-first-startup-step-and-a-signal-during-the-start-stops-it-at-the-next-step.md) | A node hears SIGTERM and SIGINT from before its first startup step, and a signal during the start stops it at the next step | Accepted |
| [0167](0167-a-node-that-does-not-run-gives-back-the-lease-it-took.md) | A node that does not run gives back the lease it took | Accepted |
| [0168](0168-a-node-logs-each-address-it-bound-and-the-tests-bind-port-zero-and-read-them.md) | A node logs each address it bound, and the tests bind port zero and read them | Accepted |
| [0169](0169-a-node-binds-every-port-before-its-control-and-data-ports-serve.md) | A node binds every port before its control and data ports serve | Accepted |
| 0170 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0171](0171-the-answer-to-a-cancel-carries-the-calls-status-only-for-a-party-the-attach-rule-admits-and-its-state-alone-for-any-other.md) | The answer to a cancel carries the call's status only for a party the attach rule admits, and its state alone for any other | Accepted. Amends [0142](0142-a-cancel-by-key-is-served-to-a-caller-that-lists-cancel_by_key-and-its-refusals-are-the-statuses-of-a-cancel-by-call-id.md) |
| [0172](0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md) | A move names whose call it was, so that metrics are counted from the answer of a transition | Accepted. Amends [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) |
| [0173](0173-a-refused-admission-is-counted-from-what-the-admission-answered.md) | A refused admission is counted from what the admission answered | Accepted |
| [0174](0174-a-move-names-what-the-end-of-an-attempt-led-to-so-that-retries-and-redeliveries-are-counted-from-the-answer-of-a-transition.md) | A move names what the end of an attempt led to, so that retries and redeliveries are counted from the answer of a transition | Accepted. Amends [0172](0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md) |
| 0175 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0176](0176-the-clock-port-also-waits-so-that-a-test-holds-every-duration-a-node-waits-on.md) | The Clock port also waits, so that a test holds every duration a node waits on | Accepted; amended by [0221](0221-the-ticks-of-the-reapers-and-the-sweepers-wait-on-the-clock-port.md), which moves the readiness probe cadence onto the Clock port |
| [0177](0177-a-cluster-on-a-manual-clock-can-stand-still-between-its-advances.md) | A cluster on a manual clock stands still between its advances | Accepted |
| 0178 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| 0179 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0180](0180-a-node-s-shutdown-ends-within-the-drain-timeout-plus-the-shutdown-grace-and-what-is-still-open-then-is-cut.md) | A node's shutdown ends within `node.drain_timeout` plus `node.shutdown_grace`, and what is still open then is cut | Accepted |
| 0181 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0182](0182-the-benchmark-harness-is-a-binary-that-drives-real-nodes-and-prints-a-table.md) | The benchmark harness is a binary that drives real nodes and prints a table | Accepted; amended by [0188](0188-the-benchmark-harness-limits-each-node-to-two-cpus-repeats-every-benchmark-and-measures-connections.md) |
| 0183 | Never assigned: the number was skipped, and numbers are never reused | n/a |
| [0184](0184-a-seed-chooses-what-chaos-hits-and-at-which-observed-point-and-never-when.md) | A seed chooses what chaos hits and at which observed point, and never when | Accepted |
| [0185](0185-a-node-sets-no-delay-on-every-connection-a-listener-accepts.md) | A node sets no-delay on every connection a listener accepts | Accepted |
| [0186](0186-a-registration-is-woken-by-the-notifications-of-its-queues-and-polls-where-it-has-none.md) | A registration is woken by the notifications of its queues and polls where it has none | Accepted; amended by [0220](0220-a-notification-wakes-one-registration-per-op-and-group-and-a-claim-that-took-something-wakes-the-next.md) |
| [0187](0187-the-backoff-draw-of-a-node-is-injected-into-everything-that-ends-an-attempt.md) | The backoff draw of a node is injected into everything that ends an attempt | Accepted |
| [0188](0188-the-benchmark-harness-limits-each-node-to-two-cpus-repeats-every-benchmark-and-measures-connections.md) | The benchmark harness limits each node to two CPUs, repeats every benchmark and measures connections | Accepted |
| [0189](0189-the-end-to-end-job-runs-in-three-shards-of-nextests-count-partition.md) | The end-to-end job runs in three shards of nextest's count partition | Accepted |
| [0190](0190-span-ids-are-stored-on-the-call-and-on-each-attempt-the-node-draws-them-and-the-backend-keeps-the-first.md) | Span ids are stored on the call and on each attempt: the node draws them and the Backend keeps the first | Accepted. Amends [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) |
| [0191](0191-layout-1-is-unreleased-so-its-fields-change-freely.md) | Layout 1 is unreleased, so its fields change freely | Accepted |
| [0192](0192-the-backend-stamps-a-progress-report-with-its-own-time.md) | The Backend stamps a progress report with its own time, and a report carries an id that tells it from another of equal content | Accepted |
| [0193](0193-a-claim-passes-over-at-most-256-entries-of-each-queue-and-says-when-it-stopped.md) | A claim passes over at most 256 entries of each queue and says when it stopped | Accepted |
| [0194](0194-a-claim-that-stopped-at-the-bound-hands-out-a-continuation-and-the-backend-keeps-no-cursor.md) | A claim that stopped at the bound hands out a continuation, and the Backend keeps no cursor | Accepted |
| [0195](0195-the-node-claims-again-at-once-while-the-answer-says-it-stopped-at-the-bound.md) | The node claims again at once while the answer carries a continuation | Accepted |
| [0196](0196-a-claim-starts-at-the-head-of-every-queue-unless-its-request-carries-a-continuation.md) | A claim starts at the head of every queue unless its request carries a continuation | Accepted |
| [0197](0197-a-reaper-claim-carries-an-id-so-that-the-node-repeats-it-after-a-lost-answer-and-releases-it-when-it-gives-up.md) | A reaper claim carries an id, so that the node repeats it after a lost answer and releases it when it gives up | Accepted |
| [0198](0198-at-the-call-deadline-the-pending-end-of-another-attempt-that-no-responder-produced-becomes-deadline-exceeded-and-a-produced-result-stays.md) | At the call deadline the pending end of another attempt that no responder produced becomes `DEADLINE_EXCEEDED`, and a produced result stays | Accepted. Amends [0126](0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md) |
| [0199](0199-a-claim-chain-is-at-most-four-claims-a-turn-and-the-continuation-is-the-registrations-next-claim.md) | A claim chain is at most four claims a turn, and the continuation is the registration's next claim | Accepted. Amended by [0233](0233-a-use-case-that-awaits-the-backend-is-three-steps-and-only-the-first-and-last-touch-the-sessions-state.md) |
| [0200](0200-the-control-ui-is-off-until-a-release-serves-one.md) | The control UI is off until a release serves one | Accepted |
| [0201](0201-a-client-auth-listener-without-an-auth-client-section-is-a-structural-violation.md) | A client-auth listener without an `auth.client` section is a structural violation | Accepted; amends 0047 |
| [0202](0202-the-keys-of-every-issuer-are-fetched-in-the-background-by-a-task-of-ostrel-auth.md) | The keys of every issuer are fetched in the background by a task of `ostrel-auth` | Accepted |
| [0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md) | A quota keyed by who calls warns where a Listener takes callers nobody identified | Accepted |
| [0204](0204-an-op-quota-named-like-a-cluster-quota-that-covers-the-op-warns-at-a-push.md) | An op quota named like a cluster quota that covers the op warns at a push | Accepted |
| [0205](0205-config-check-prints-its-warnings-on-the-error-stream-and-exits-zero.md) | `config check` prints its warnings on the error stream and exits zero | Accepted |
| [0210](0210-an-attempt-is-stopped-by-the-time-its-node-says-it-has-left-counted-on-the-responders-monotonic-clock.md) | An attempt is stopped by the time its node says it has left, counted on the responder's monotonic clock | Accepted. Amends [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md) |
| [0211](0211-a-registration-declares-its-own-labels-in-its-register.md) | A registration declares its own labels in its `Register` | Accepted. Amends [0087](0087-one-session-for-every-contract-a-responder-serves.md) |
| [0212](0212-a-caller-that-joins-a-call-is-told-the-values-of-that-call.md) | A caller that joins a call is told the values of that call | Accepted. Amends [0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md) |
| [0213](0213-the-node-builds-its-own-http2-connections.md) | The node builds its own HTTP/2 connections | Accepted |
| [0214](0214-a-request-proved-never-written-is-submitted-once-more-on-a-fresh-connection.md) | A request proved never written is submitted once more on a fresh connection | Accepted |
| [0215](0215-a-resumed-session-heartbeats-as-it-opens.md) | A resumed Session heartbeats as it opens | Accepted |
| [0216](0216-the-sdk-names-no-tonic-type-and-says-which-of-its-enums-may-grow.md) | The SDK names no tonic type and says which of its enums may grow | Accepted |
| [0217](0217-the-builders-of-a-generated-call-take-plain-values-and-refuse-an-invalid-one-when-the-call-is-awaited.md) | The builders of a generated call take plain values and refuse an invalid one when the call is awaited | Accepted |
| [0218](0218-the-sdk-takes-the-original-shape-of-the-long-call-and-the-handler-and-keeps-three-of-its-own.md) | The SDK takes the original shape of the long call and the handler, and keeps three of its own | Accepted |
| [0219](0219-an-invocation-no-registration-claimed-within-its-queue-expiry-is-selected-a-group-again-avoiding-the-groups-that-did-not-claim-it.md) | An invocation no registration claimed within its queue expiry is selected a group again, avoiding the groups that did not claim it | Accepted |
| [0220](0220-a-notification-wakes-one-registration-per-op-and-group-and-a-claim-that-took-something-wakes-the-next.md) | A notification wakes one registration per op and group, and a claim that took something wakes the next | Accepted |
| [0221](0221-the-ticks-of-the-reapers-and-the-sweepers-wait-on-the-clock-port.md) | The ticks of the reapers and the sweepers wait on the Clock port | Accepted |
| [0222](0222-the-node-that-ends-an-attempt-with-a-retry-times-it-on-the-clock-port-and-the-reaper-stays-what-guarantees-it.md) | The node that ends an attempt with a retry times it on the Clock port, and the reaper stays what guarantees it | Accepted. Amends [0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md) |
| [0223](0223-a-local-rate-decision-is-made-at-the-latest-backend-time-the-node-has-read.md) | A local rate decision is made at the latest Backend time the node has read | Accepted |
| [0224](0224-the-token-endpoints-limits-are-configured-by-two-keys-and-bucketed-by-source-address-and-claimed-client-id.md) | The token endpoint's limits are configured by two keys and bucketed by source address and claimed client id | Accepted. Amended by [0225](0225-the-token-endpoints-limits-are-decided-on-the-monotonic-reading-of-the-node.md) |
| [0225](0225-the-token-endpoints-limits-are-decided-on-the-monotonic-reading-of-the-node.md) | The token endpoint's limits are decided on the monotonic reading of the node | Accepted. Amends [0224](0224-the-token-endpoints-limits-are-configured-by-two-keys-and-bucketed-by-source-address-and-claimed-client-id.md) |
| [0226](0226-a-scenario-learns-the-loops-of-a-node-by-asking-it-and-the-answer-is-taken-after-the-ask.md) | A scenario learns the loops of a node by asking it, and the answer is taken after the ask | Accepted |
| [0227](0227-the-wake-of-waiting-calls-is-a-named-loop-and-the-steps-without-a-loop-are-counted.md) | The wake of waiting calls is a named loop, and the steps without a loop are counted | Accepted |
| [0228](0228-the-sdks-timers-read-one-injected-time-seam-and-an-end-to-end-party-opts-into-the-manual-clock.md) | The SDK's timers read one injected time seam, and an end-to-end party opts into the manual clock | Accepted |
| [0229](0229-the-session-reads-its-status-without-waiting-and-a-canceled-request-is-not-trusted-as-unwritten.md) | The Session reads the status of a closed stream without waiting, and a request hyper reports canceled is not trusted as unwritten | Accepted |
| [0230](0230-a-node-built-with-the-profiling-feature-samples-itself-and-writes-folded-stacks-when-it-ends.md) | A node built with the profiling feature samples itself and writes folded stacks when it ends | Accepted |
| [0231](0231-the-benchmarks-measure-the-ostrel-binary-built-apart-from-the-test-only-features.md) | The benchmarks measure the ostrel binary, built apart from the test-only features | Accepted |
| [0232](0232-the-session-conversation-runs-its-backend-steps-concurrently-and-the-loop-alone-books-them.md) | The Session conversation runs its Backend steps concurrently, and the loop alone books them | Accepted; amended by [0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md) |
| [0233](0233-a-use-case-that-awaits-the-backend-is-three-steps-and-only-the-first-and-last-touch-the-sessions-state.md) | A use case that awaits the Backend is three steps, and only the first and last touch the Session's state | Accepted |
| [0234](0234-the-call-header-payload-is-item-1-of-up-and-counts-against-its-grant-and-a-streaming-op-needs-a-window.md) | The CallHeader payload is item 1 of `up` and counts against its grant, and a streaming op needs a window | Accepted |
| [0235](0235-the-initial-grant-has-a-byte-side-and-bytes-are-always-part-of-a-grant.md) | The initial grant has a byte side, and bytes are always part of a grant | Accepted. Amends [0079](0079-grpc-edge-for-responders.md) |
| [0236](0236-the-sdk-numbers-a-half-close-and-the-writer-node-appends-the-seq-it-was-given.md) | The SDK numbers a half-close, and the writer node appends the seq it was given | Accepted |
| [0237](0237-a-node-reads-the-protocol-and-the-capabilities-of-its-clients-and-gates-only-streams.md) | A node reads the protocol and the capabilities of its clients, and gates only `streams` | Accepted. Amends [0079](0079-grpc-edge-for-responders.md) |
| [0240](0240-a-stream-channel-keeps-its-accounting-with-its-call-and-an-append-is-judged-in-one-order.md) | A stream channel keeps its accounting with its call, and an append is judged in one order | Accepted |
| [0241](0241-the-backend-names-the-streaming-calls-of-a-node-and-a-call-leaves-every-node-in-the-step-that-ends-it.md) | The Backend names the streaming calls of a node, and a call leaves every node in the step that ends it | Accepted |
| [0242](0242-the-backend-ends-a-stream-idle-or-interrupted-as-a-call-ending-with-a-reason-and-the-idle-end-is-stale-once-an-item-moved-its-entry.md) | The Backend ends a stream idle or interrupted as a call ending with a reason, and the idle end is stale once an item moved its entry | Accepted |
| [0243](0243-the-claim-of-a-streaming-call-arms-its-idle-entry.md) | The claim of a streaming call arms its idle entry | Accepted |
| [0245](0245-a-streaming-call-is-admitted-with-its-channels-open-and-its-invocation-is-told-from-them.md) | A streaming call is admitted with its channels open, and its invocation is told from them | Accepted |
| [0246](0246-the-wire-credits-are-additive-the-grant-is-cumulative-and-the-node-that-grants-a-channel-keeps-the-total.md) | The wire's credits are additive, the grant is cumulative, and the node that grants a channel keeps the total | Accepted |
| [0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md) | The stream frames of a Session are steps keyed by the attempt, with slots of their own | Accepted |
| [0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md) | A node reads the channel it forwards from its own position, and learns of credits by notification and by poll | Accepted |
| [0249](0249-what-a-node-forwards-of-a-stream-is-one-pass-over-its-channels-and-a-caller-is-told-the-end-of-down-by-the-final-frame.md) | What a node forwards of a stream is one pass over its channels, and a caller is told the end of `down` by the `Final` frame | Accepted; amended by [0250](0250-a-call-is-never-finished-to-its-caller-after-a-drain-that-did-not-reach-the-end-of-down.md) |
| [0251](0251-a-stream-that-ends-is-ended-by-the-backend-and-both-sides-are-told-by-the-paths-a-stop-already-takes.md) | A stream that ends is ended by the Backend, and both sides are told by the paths a stop already takes | Accepted |
| [0252](0252-a-stream-that-breaks-its-policy-is-ended-by-a-resolve-that-carries-the-outcome-and-its-items-are-judged-where-they-are-taken.md) | A stream that breaks its policy is ended by a resolve that carries the outcome, and its items are judged where they are taken | Accepted |
