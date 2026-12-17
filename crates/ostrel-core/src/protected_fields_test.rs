use ostrel_crypto::Purpose;

use super::*;

const SPEC: &str = include_str!("../../../docs/spec/27-payload-encryption.md");

fn observed(field: &'static str, plain: &[u8], unsealed: &[u8], sealed: &[u8]) -> Observed {
    Observed {
        field,
        plain: plain.to_vec(),
        unsealed_run: unsealed.to_vec(),
        sealed_run: sealed.to_vec(),
    }
}

fn all_of(via: Via, plain: &[u8], unsealed: &[u8], sealed: &[u8]) -> Vec<Observed> {
    sealed_by(via)
        .into_iter()
        .map(|field| observed(field, plain, unsealed, sealed))
        .collect()
}

#[test]
fn the_fields_are_the_ones_the_spec_lists_as_stored_user_data() {
    let sentence = SPEC
        .lines()
        .find(|line| line.starts_with("Request payloads, "))
        .expect("the spec lists what is stored");
    let list = sentence
        .split(". ")
        .next()
        .expect("the list is the first sentence")
        .replace(" and ", ", ");
    let spec: Vec<&str> = list.split(", ").collect();

    let table: Vec<&str> = FIELDS.iter().filter_map(|field| field.spec_term).collect();

    assert_eq!(table, spec);
}

#[test]
fn every_purpose_of_an_envelope_belongs_to_a_field() {
    let mut claimed: Vec<&str> = FIELDS
        .iter()
        .flat_map(|field| field.purposes.iter().map(|purpose| purpose.name()))
        .collect();
    claimed.sort_unstable();
    claimed.dedup();
    let mut every: Vec<&str> = Purpose::ALL.iter().map(|purpose| purpose.name()).collect();
    every.sort_unstable();

    assert_eq!(claimed, every);
}

#[test]
fn no_field_is_left_in_the_clear() {
    assert_eq!(deferred(), Vec::<(&str, &str)>::new());
}

#[test]
fn a_scenario_that_saw_every_field_sealed_has_no_finding() {
    let seen = all_of(Via::Admission, b"marker", b"..marker..", b"..sealed..");

    assert_eq!(findings(Via::Admission, &seen), Vec::<String>::new());
}

#[test]
fn a_field_that_reached_an_adapter_unsealed_is_a_finding() {
    let mut seen = all_of(Via::Completion, b"marker", b"..marker..", b"..sealed..");
    seen[1].sealed_run = b"..marker..".to_vec();

    assert_eq!(
        findings(Via::Completion, &seen),
        vec!["cached dedup result: reached an adapter unsealed with encryption on".to_owned()]
    );
}

#[test]
fn a_marker_an_adapter_never_saw_without_a_seal_proves_nothing() {
    let mut seen = all_of(Via::Completion, b"marker", b"..marker..", b"..sealed..");
    seen[0].unsealed_run = b"..other..".to_vec();

    assert_eq!(
        findings(Via::Completion, &seen),
        vec!["result: the marker is not in what an adapter is handed without a seal, so the scenario proves nothing".to_owned()]
    );
}

#[test]
fn an_empty_marker_proves_nothing() {
    let mut seen = all_of(Via::Completion, b"marker", b"..marker..", b"..sealed..");
    seen[0].plain = Vec::new();

    assert_eq!(findings(Via::Completion, &seen).len(), 1);
}

#[test]
fn a_scenario_that_leaves_a_field_unobserved_is_a_finding() {
    let mut seen = all_of(Via::Admission, b"marker", b"..marker..", b"..sealed..");
    seen.pop();

    let found = findings(Via::Admission, &seen);

    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("observed ["), "{found:?}");
}

mod stored_structure {
    use bytes::Bytes;
    use ostrel_backend::types::{AppErrorBlob, AttemptResult, NewCall, StoredResult, StreamItem};
    use ostrel_proto::ostrel::gateway::v1::{AppError, BranchResult, Outcome};
    use ostrel_proto::ostrel::internal::v1::CallRecordInit;

    use super::*;

    /// How a stored field is kept from an adapter in the clear.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kept {
        /// Sealed by the use case: the rows of `FIELDS` that name it.
        Sealed(&'static [&'static str]),
        /// Not on the spec's list of stored user data, and why.
        Exempt(&'static str),
    }

    use Kept::{Exempt, Sealed};

    const A_FACT: &str =
        "an identifier or a fact about the call that the Backend reads to serve it";
    const THE_POLICY: &str = "the effective policy of the call, which every later decision reads";
    const A_HASH: &str = "a digest the Backend compares, never the value";
    const A_TIME: &str = "an instant or a span the Backend schedules by";
    const DIAGNOSTIC: &str =
        "diagnostic text of the outcome, which the spec does not list as user data";

    /// Every field of the record an admission writes, each with how it is kept. The destructuring names every
    /// field, so a field added to the record stops this from compiling until it is listed here.
    fn call_record_init(init: &CallRecordInit) -> Vec<(&'static str, Kept)> {
        let CallRecordInit {
            call_id: _,
            op_id: _,
            contract: _,
            revision: _,
            content_hash: _,
            exchange_pattern: _,
            policy: _,
            tenant: _,
            scope: _,
            client_id: _,
            user_subject: _,
            user_issuer: _,
            idempotency_key: _,
            request: _,
            forward: _,
            metadata: _,
            trace: _,
            caller_node: _,
            stop_grace_ms: _,
            pinned_group: _,
            first_item_carried: _,
            trace_user_attributes: _,
            sealed_trace_user_attributes: _,
        } = init;
        vec![
            ("CallRecordInit.call_id", Exempt(A_FACT)),
            ("CallRecordInit.op_id", Exempt(A_FACT)),
            ("CallRecordInit.contract", Exempt(A_FACT)),
            ("CallRecordInit.revision", Exempt(A_FACT)),
            ("CallRecordInit.content_hash", Exempt(A_FACT)),
            ("CallRecordInit.exchange_pattern", Exempt(A_FACT)),
            ("CallRecordInit.policy", Exempt(THE_POLICY)),
            ("CallRecordInit.tenant", Exempt(A_FACT)),
            (
                "CallRecordInit.scope",
                Exempt("the dedup scope, which the Backend compares; not on the spec's list"),
            ),
            ("CallRecordInit.client_id", Exempt(A_FACT)),
            (
                "CallRecordInit.user_subject",
                Exempt(
                    "the identity of the user, which listings and authorization read; not on the spec's list",
                ),
            ),
            (
                "CallRecordInit.user_issuer",
                Exempt(
                    "the identity of the user, which listings and authorization read; not on the spec's list",
                ),
            ),
            (
                "CallRecordInit.idempotency_key",
                Exempt(
                    "the key the caller chose, which the record names to tell a duplicate; not on the spec's list",
                ),
            ),
            ("CallRecordInit.request", Sealed(&["request"])),
            ("CallRecordInit.forward", Sealed(&["forward blob"])),
            ("CallRecordInit.metadata", Sealed(&["custom metadata"])),
            (
                "CallRecordInit.trace",
                Exempt("the trace context of the call span: ids and flags"),
            ),
            ("CallRecordInit.caller_node", Exempt(A_FACT)),
            ("CallRecordInit.stop_grace_ms", Exempt(A_TIME)),
            ("CallRecordInit.pinned_group", Exempt(A_FACT)),
            ("CallRecordInit.first_item_carried", Exempt(A_FACT)),
            (
                "CallRecordInit.trace_user_attributes",
                Sealed(&["span user attributes"]),
            ),
            (
                "CallRecordInit.sealed_trace_user_attributes",
                Sealed(&["span user attributes"]),
            ),
        ]
    }

    fn new_call(call: &NewCall) -> Vec<(&'static str, Kept)> {
        let NewCall {
            call_id: _,
            op: _,
            record,
            forwarded_token: _,
            deadline: _,
            dispatch_grace: _,
            dedup: _,
            quotas: _,
            span_id: _,
        } = call;
        let mut fields = vec![
            ("NewCall.call_id", Exempt(A_FACT)),
            ("NewCall.op", Exempt(A_FACT)),
            ("NewCall.forwarded_token", Sealed(&["forwarded token"])),
            ("NewCall.deadline", Exempt(A_TIME)),
            ("NewCall.dispatch_grace", Exempt(A_TIME)),
            ("NewCall.dedup", Exempt(A_HASH)),
            ("NewCall.quotas", Exempt(A_HASH)),
            ("NewCall.span_id", Exempt(A_TIME)),
        ];
        fields.extend(call_record_init(record));
        fields
    }

    fn outcome(outcome: &Outcome) -> Vec<(&'static str, Kept)> {
        let Outcome {
            code: _,
            executed: _,
            reject_reason: _,
            app_error: _,
            detail: _,
            detail_code: _,
            attempts: _,
            retry_after: _,
            call_id: _,
            quota_limit: _,
        } = outcome;
        vec![
            ("Outcome.code", Exempt(A_FACT)),
            ("Outcome.executed", Exempt(A_FACT)),
            ("Outcome.reject_reason", Exempt(A_FACT)),
            (
                "Outcome.app_error",
                Exempt("its payload is sealed, see AppError.payload"),
            ),
            ("Outcome.detail", Exempt(DIAGNOSTIC)),
            ("Outcome.detail_code", Exempt(A_FACT)),
            ("Outcome.attempts", Exempt(A_FACT)),
            ("Outcome.retry_after", Exempt(A_TIME)),
            ("Outcome.call_id", Exempt(A_FACT)),
            ("Outcome.quota_limit", Exempt(A_FACT)),
        ]
    }

    fn app_error(error: &AppError) -> Vec<(&'static str, Kept)> {
        let AppError {
            r#type: _,
            payload: _,
            retryable: _,
            message: _,
        } = error;
        vec![
            (
                "AppError.type",
                Exempt("the name of the declared error type, which the contract publishes"),
            ),
            (
                "AppError.payload",
                Sealed(&["app error payload", "cached dedup error"]),
            ),
            ("AppError.retryable", Exempt(A_FACT)),
            ("AppError.message", Exempt(DIAGNOSTIC)),
        ]
    }

    fn branch_result(branch: &BranchResult) -> Vec<(&'static str, Kept)> {
        let BranchResult {
            group: _,
            outcome: _,
            payload: _,
        } = branch;
        vec![
            ("BranchResult.group", Exempt(A_FACT)),
            ("BranchResult.outcome", Exempt("an Outcome, see Outcome")),
            ("BranchResult.payload", Sealed(&["result"])),
        ]
    }

    fn stored_result(stored: &StoredResult) -> Vec<(&'static str, Kept)> {
        let StoredResult {
            outcome: _,
            payload: _,
            branches: _,
        } = stored;
        vec![
            ("StoredResult.outcome", Exempt("an Outcome, see Outcome")),
            (
                "StoredResult.payload",
                Sealed(&["result", "cached dedup result"]),
            ),
            (
                "StoredResult.branches",
                Exempt("BranchResults, see BranchResult"),
            ),
        ]
    }

    fn stream_item(item: &StreamItem) -> Vec<(&'static str, Kept)> {
        match item {
            StreamItem::Item {
                seq: _,
                payload: _,
                charged: _,
            } => vec![
                ("StreamItem::Item.seq", Exempt(A_FACT)),
                ("StreamItem::Item.payload", Sealed(&["stream item"])),
                (
                    "StreamItem::Item.charged",
                    Exempt("the size of the plaintext, which the credit window counts"),
                ),
            ],
            StreamItem::End { seq: _ } => vec![("StreamItem::End.seq", Exempt(A_FACT))],
        }
    }

    fn attempt_result(result: &AttemptResult) -> Vec<(&'static str, Kept)> {
        match result {
            AttemptResult::Ok { result: _ } => {
                vec![("AttemptResult::Ok.result", Sealed(&["result"]))]
            }
            AttemptResult::AppError {
                err: _,
                retryable: _,
            } => vec![
                (
                    "AttemptResult::AppError.err",
                    Exempt("an AppError, see AppError"),
                ),
                ("AttemptResult::AppError.retryable", Exempt(A_FACT)),
            ],
            AttemptResult::Failed {
                detail: _,
                detail_code: _,
            } => vec![
                ("AttemptResult::Failed.detail", Exempt(DIAGNOSTIC)),
                ("AttemptResult::Failed.detail_code", Exempt(A_FACT)),
            ],
            AttemptResult::Cancelled => Vec::new(),
        }
    }

    fn the_stored_structure() -> Vec<(&'static str, Kept)> {
        let item = StreamItem::Item {
            seq: 1,
            payload: Bytes::new(),
            charged: 0,
        };
        let samples = [
            attempt_result(&AttemptResult::Ok {
                result: Bytes::new(),
            }),
            attempt_result(&AttemptResult::AppError {
                err: AppErrorBlob(Bytes::new()),
                retryable: false,
            }),
            attempt_result(&AttemptResult::Failed {
                detail: String::new(),
                detail_code: String::new(),
            }),
            attempt_result(&AttemptResult::Cancelled),
            stream_item(&item),
            stream_item(&StreamItem::End { seq: 1 }),
            new_call_of_defaults(),
            outcome(&Outcome::default()),
            app_error(&AppError::default()),
            branch_result(&BranchResult::default()),
            stored_result(&StoredResult::default()),
        ];
        samples.into_iter().flatten().collect()
    }

    fn new_call_of_defaults() -> Vec<(&'static str, Kept)> {
        let call = crate::test_support::new_call(
            crate::test_support::CallSettings::default(),
            ostrel_backend::Clock::now(&*crate::test_support::backend_clock()),
        );
        new_call(&call)
    }

    #[test]
    fn every_field_of_a_stored_record_is_sealed_by_a_row_of_the_table_or_exempt_with_a_reason() {
        let structure = the_stored_structure();

        for (field, kept) in &structure {
            match kept {
                Sealed(rows) => {
                    for row in *rows {
                        assert!(
                            FIELDS.iter().any(|field| field.name == *row),
                            "{field} names the row {row}, which the table does not have"
                        );
                    }
                }
                Exempt(reason) => assert!(!reason.is_empty(), "{field} is exempt for no reason"),
            }
        }
        let mut names: Vec<&str> = structure.iter().map(|(field, _kept)| *field).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "a field is listed twice");
    }

    #[test]
    fn every_row_of_the_table_is_the_seal_of_a_stored_field() {
        let structure = the_stored_structure();
        let sealed: Vec<&str> = structure
            .iter()
            .filter_map(|(_field, kept)| match kept {
                Sealed(rows) => Some(rows.iter().copied()),
                Exempt(_) => None,
            })
            .flatten()
            .collect();

        let floating: Vec<&str> = FIELDS
            .iter()
            .map(|field| field.name)
            .filter(|name| !sealed.contains(name))
            .collect();

        assert_eq!(floating, Vec::<&str>::new());
    }
}
