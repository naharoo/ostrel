use ostrel_backend::BackendError;

use super::*;

#[test]
fn a_rolled_back_conflict_a_timeout_the_server_reports_and_a_refusal_before_running_are_not_executed()
 {
    for code in [
        "40001", "40P01", "57014", "55P03", "53300", "25006", "57P03",
    ] {
        assert_eq!(class_of(Some(code), false), Class::NotExecuted, "{code}");
    }
}

#[test]
fn any_other_error_the_server_reports_is_internal() {
    for code in ["23505", "42P01", "42501", "P0001", "XX000", "22003"] {
        assert_eq!(class_of(Some(code), false), Class::Internal, "{code}");
    }
}

#[test]
fn a_connection_the_server_ended_or_could_not_keep_leaves_the_outcome_unknown() {
    for code in ["08000", "08003", "08006", "08P01", "57P01", "57P02"] {
        assert_eq!(class_of(Some(code), false), Class::Ambiguous, "{code}");
    }
}

#[test]
fn a_lost_connection_leaves_the_outcome_unknown() {
    assert_eq!(class_of(None, true), Class::Ambiguous);
}

#[test]
fn a_failure_that_is_neither_the_servers_nor_a_lost_connection_is_internal() {
    assert_eq!(class_of(None, false), Class::Internal);
}

#[test]
fn the_server_code_decides_even_when_the_connection_is_gone_afterwards() {
    assert_eq!(class_of(Some("40001"), true), Class::NotExecuted);
}

#[test]
fn an_error_of_the_adapter_is_an_internal_error_that_keeps_its_cause() {
    let error: BackendError = PostgresBackendError::SeqExhausted.into();

    let BackendError::Internal { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        source.to_string(),
        "the contracts change sequence is exhausted"
    );
    assert_eq!(
        source.downcast_ref::<PostgresBackendError>(),
        Some(&PostgresBackendError::SeqExhausted)
    );
}

#[test]
fn a_server_below_the_minimum_version_is_refused_naming_both_versions() {
    let error = ConnectError::ServerTooOld {
        found: "14.9".to_owned(),
        required: 15,
    };

    assert_eq!(
        error.to_string(),
        "Postgres 14.9 is older than the Postgres 15 this node needs"
    );
}

#[test]
fn an_answer_of_the_wrong_shape_says_what_was_asked() {
    let error = PostgresBackendError::UnexpectedReply {
        statement: "the database time",
        expected: "one row",
    };

    assert_eq!(
        error.to_string(),
        "Postgres answered the database time with something other than one row"
    );
}

#[test]
fn a_command_that_went_unanswered_names_how_long_it_waited() {
    let error = PostgresBackendError::CommandUnanswered {
        within: Duration::from_secs(2),
    };

    assert_eq!(
        error.to_string(),
        "a command to Postgres answered nothing within 2s"
    );
}

#[test]
fn an_unanswered_command_is_ambiguous_when_it_was_sent_and_not_executed_when_it_changes_nothing() {
    let within = Duration::from_secs(2);
    let sent = unanswered_after_send(within);
    let reading = unanswered_before_any_write(within);

    let named = |source: &(dyn Error + Send + Sync + 'static)| {
        source.downcast_ref::<PostgresBackendError>().cloned()
    };
    let expected = Some(PostgresBackendError::CommandUnanswered { within });
    assert!(
        matches!(&sent, BackendError::Ambiguous { source } if named(source.as_ref()) == expected),
        "{sent:?}"
    );
    assert!(
        matches!(&reading, BackendError::NotExecuted { source } if named(source.as_ref()) == expected),
        "{reading:?}"
    );
}
