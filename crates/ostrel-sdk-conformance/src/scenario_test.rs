use super::{Action, Problem, Scenario, ScenarioError};
use crate::rpc::Rpc;

fn loaded(steps: &str) -> Result<Scenario, ScenarioError> {
    Scenario::from_yaml(
        "a_scenario",
        &format!("name: a_scenario\nsummary: s\nsteps:\n{steps}"),
    )
}

fn problem_of(steps: &str) -> Problem {
    loaded(steps).unwrap_err().problem
}

#[test]
fn a_scenario_loads_with_its_steps_in_order_and_their_labels() {
    let scenario = Scenario::from_yaml(
        "reattach",
        r"
name: reattach
summary: a break after Accepted re-attaches
covers: [A3, R3]
driver_env: {OSTREL_X: '1'}
steps:
  - command: {cmd: connect, with: {auth: {method: client_secret}}}
  - label: opened
    accept: {rpc: Invoke, as: s1, headers: {ostrel-sdk: {$any: true}}}
  - expect: {from: s1, frame: {header: {op: $op}}}
  - send: {to: s1, frame: {accepted: {call_id: c-1}}}
  - reset: {stream: s1, code: CANCEL}
",
    )
    .unwrap();
    assert_eq!(scenario.name, "reattach");
    assert_eq!(scenario.covers, ["A3", "R3"]);
    assert_eq!(scenario.driver_env["OSTREL_X"], "1");
    assert_eq!(scenario.steps.len(), 5);
    assert_eq!(scenario.steps[1].label.as_deref(), Some("opened"));
    assert!(
        matches!(&scenario.steps[0].action, Action::Command(c) if c.cmd == "connect" && c.wait)
    );
    assert!(
        matches!(&scenario.steps[1].action, Action::Accept(a) if a.rpc == Rpc::Invoke && a.id == "s1")
    );
}

#[test]
fn a_file_that_is_not_yaml_is_refused() {
    let error = Scenario::from_yaml("x", "name: [").unwrap_err();
    assert!(matches!(error.problem, Problem::Unreadable(_)), "{error}");
}

#[test]
fn a_field_nobody_defined_is_refused_so_a_typo_fails_the_load() {
    let error =
        Scenario::from_yaml("x", "name: x\nsummary: s\nsurprise: 1\nsteps: []\n").unwrap_err();
    assert!(matches!(error.problem, Problem::Unreadable(_)), "{error}");
}

#[test]
fn a_name_that_is_not_a_file_stem_is_refused() {
    let error = Scenario::from_yaml("x", "name: Not-Ok\nsummary: s\nsteps: []\n").unwrap_err();
    assert_eq!(error.problem, Problem::BadName("Not-Ok".to_owned()));
}

#[test]
fn the_name_must_be_the_one_the_file_has() {
    let error =
        Scenario::from_yaml("file_name", "name: other_name\nsummary: s\nsteps: []\n").unwrap_err();
    assert_eq!(error.problem, Problem::BadName("other_name".to_owned()));
}

#[test]
fn a_step_with_two_actions_is_refused() {
    let problem = problem_of("  - accept: {rpc: Invoke, as: s1}\n    hangup: {connection: 1}\n");
    assert!(
        matches!(problem, Problem::BadStep { step: 1, .. }),
        "{problem}"
    );
}

#[test]
fn a_step_with_no_action_is_refused() {
    let problem = problem_of("  - label: lonely\n");
    assert!(
        matches!(problem, Problem::BadStep { step: 1, .. }),
        "{problem}"
    );
}

#[test]
fn a_step_nobody_defined_is_refused() {
    let problem = problem_of("  - dance: {}\n");
    assert!(
        matches!(problem, Problem::BadStep { step: 1, .. }),
        "{problem}"
    );
}

#[test]
fn two_steps_with_one_label_are_refused() {
    let problem = problem_of(
        "  - label: a\n    accept: {rpc: Invoke, as: s1}\n  - label: a\n    accept: {rpc: Invoke, as: s2}\n",
    );
    assert_eq!(problem, Problem::DuplicateLabel("a".to_owned()));
}

#[test]
fn an_exchange_is_named_before_a_step_reads_it() {
    let problem = problem_of("  - expect: {from: s1, frame: {}}\n");
    assert_eq!(
        problem,
        Problem::Unknown {
            step: 1,
            name: "s1".to_owned()
        }
    );
}

#[test]
fn an_exchange_named_twice_is_refused() {
    let problem =
        problem_of("  - accept: {rpc: Invoke, as: s1}\n  - accept: {rpc: Attach, as: s1}\n");
    assert_eq!(
        problem,
        Problem::Duplicate {
            step: 2,
            name: "s1".to_owned()
        }
    );
}

#[test]
fn an_expect_names_a_frame_or_an_end_and_not_both_or_neither() {
    let both = problem_of(
        "  - accept: {rpc: Invoke, as: s1}\n  - expect: {from: s1, frame: {}, end: half_close}\n",
    );
    assert!(matches!(both, Problem::Misplaced { step: 2, .. }), "{both}");
    let neither = problem_of("  - accept: {rpc: Invoke, as: s1}\n  - expect: {from: s1}\n");
    assert!(
        matches!(neither, Problem::Misplaced { step: 2, .. }),
        "{neither}"
    );
}

#[test]
fn an_end_is_half_close_or_a_reset_with_or_without_its_code() {
    for end in [
        "half_close",
        "reset",
        "reset:CANCEL",
        "reset:REFUSED_STREAM",
    ] {
        loaded(&format!(
            "  - accept: {{rpc: Invoke, as: s1}}\n  - expect: {{from: s1, end: {end}}}\n"
        ))
        .unwrap();
    }
    let problem =
        problem_of("  - accept: {rpc: Invoke, as: s1}\n  - expect: {from: s1, end: gone}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 2, .. }),
        "{problem}"
    );
}

#[test]
fn only_a_streaming_rpc_takes_a_frame_from_the_node() {
    let problem = problem_of("  - accept: {rpc: Cancel, as: x1}\n  - send: {to: x1, frame: {}}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 2, .. }),
        "{problem}"
    );
}

#[test]
fn only_a_unary_rpc_or_a_token_request_takes_a_reply() {
    let problem =
        problem_of("  - accept: {rpc: Invoke, as: s1}\n  - reply: {to: s1, message: {}}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 2, .. }),
        "{problem}"
    );
    loaded("  - accept: {rpc: Cancel, as: x1}\n  - reply: {to: x1, message: {}}\n").unwrap();
    loaded("  - accept: {rpc: Token, as: t1}\n  - reply: {to: t1, http_status: 200, body: {}}\n")
        .unwrap();
}

#[test]
fn a_token_reply_is_an_http_status_and_a_gateway_reply_is_a_message() {
    let problem =
        problem_of("  - accept: {rpc: Token, as: t1}\n  - reply: {to: t1, message: {}}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 2, .. }),
        "{problem}"
    );
    let problem =
        problem_of("  - accept: {rpc: GetCall, as: g1}\n  - reply: {to: g1, http_status: 200}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 2, .. }),
        "{problem}"
    );
}

#[test]
fn a_command_that_is_not_waited_for_can_be_completed_later_and_only_that() {
    loaded(
        "  - command: {cmd: call, as: c1, wait: false}\n  - completes: {command: c1, result: {kind: response}}\n",
    )
    .unwrap();
    let never_started = problem_of("  - completes: {command: c1}\n");
    assert_eq!(
        never_started,
        Problem::Unknown {
            step: 1,
            name: "c1".to_owned()
        }
    );
    let waited = problem_of("  - command: {cmd: call, as: c1}\n  - completes: {command: c1}\n");
    assert!(
        matches!(waited, Problem::Misplaced { step: 2, .. }),
        "{waited}"
    );
    let unnamed = problem_of("  - command: {cmd: call, wait: false}\n");
    assert!(
        matches!(unnamed, Problem::Misplaced { step: 1, .. }),
        "{unnamed}"
    );
}

#[test]
fn a_command_names_a_result_or_an_error_and_not_both() {
    let problem = problem_of("  - command: {cmd: call, result: {}, error: {}}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 1, .. }),
        "{problem}"
    );
}

#[test]
fn a_pattern_that_does_not_parse_is_refused_with_its_step() {
    let problem = problem_of(
        "  - accept: {rpc: Invoke, as: s1}\n  - expect: {from: s1, frame: {header: {op: {$bogus: 1}}}}\n",
    );
    assert!(
        matches!(problem, Problem::BadPattern { step: 2, .. }),
        "{problem}"
    );
}

#[test]
fn an_absence_is_read_only_after_a_step_that_could_have_shown_the_opposite() {
    loaded(
        "  - command: {cmd: call, as: c1, wait: false}\n  - accept: {rpc: Invoke, as: s1}\n  - label: ended\n    completes: {command: c1}\n  - expect_none: {after: ended, rpc: Invoke}\n",
    )
    .unwrap();
}

#[test]
fn an_absence_after_a_step_that_only_writes_is_refused() {
    let problem = problem_of(
        "  - accept: {rpc: Invoke, as: s1}\n  - label: wrote\n    send: {to: s1, frame: {}}\n  - expect_none: {after: wrote, rpc: Invoke}\n",
    );
    assert!(
        matches!(problem, Problem::AbsenceWithoutOpportunity { step: 3, .. }),
        "{problem}"
    );
}

#[test]
fn an_absence_names_a_step_that_came_before_it() {
    let problem = problem_of("  - expect_none: {after: later, rpc: Invoke}\n");
    assert_eq!(
        problem,
        Problem::Unknown {
            step: 1,
            name: "later".to_owned()
        }
    );
}

#[test]
fn an_absence_names_an_rpc_or_a_stream_and_not_both_or_neither() {
    let both = problem_of(
        "  - accept: {rpc: Invoke, as: s1}\n  - label: seen\n    expect: {from: s1, frame: {}}\n  - expect_none: {after: seen, rpc: Invoke, stream: s1}\n",
    );
    assert!(matches!(both, Problem::Misplaced { step: 3, .. }), "{both}");
}

#[test]
fn only_a_unary_rpc_or_a_token_request_is_accepted_with_a_request_to_match() {
    let problem = problem_of("  - accept: {rpc: Invoke, as: s1, request: {}}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 1, .. }),
        "{problem}"
    );
    loaded("  - accept: {rpc: Cancel, as: x1, request: {call_id: $id}}\n").unwrap();
    loaded("  - accept: {rpc: Token, as: t1, request: {form: {}}}\n").unwrap();
}

#[test]
fn an_until_may_wait_for_the_node_to_have_seen_a_number_of_exchanges() {
    loaded("  - until: {exchanges: 2}\n").unwrap();
    let problem = problem_of("  - until: {}\n");
    assert!(
        matches!(problem, Problem::Misplaced { step: 1, .. }),
        "{problem}"
    );
}

#[test]
fn counted_matches_the_counters_of_the_node_with_patterns_and_names_at_least_one() {
    let scenario = loaded("  - counted: {refused: {$le: 2}, connections: 0}\n").unwrap();
    assert!(matches!(&scenario.steps[0].action, Action::Counted(_)));
    assert!(matches!(
        problem_of("  - counted: {}\n"),
        Problem::Misplaced { step: 1, .. }
    ));
    assert!(matches!(
        problem_of("  - counted: {refused: {$nonsense: 1}}\n"),
        Problem::BadPattern { step: 1, .. }
    ));
    assert!(matches!(
        problem_of("  - counted: {nothing_like_it: 1}\n"),
        Problem::BadStep { step: 1, .. }
    ));
}

#[test]
fn a_counted_is_a_read_and_gives_no_absence_its_chance() {
    let problem = problem_of(
        "  - label: counted_it\n    counted: {refused: 1}\n  - expect_none: {after: counted_it, rpc: Invoke}\n",
    );
    assert!(
        matches!(problem, Problem::AbsenceWithoutOpportunity { step: 2, .. }),
        "{problem:?}"
    );
}

#[test]
fn a_node_whose_listener_is_closed_takes_no_connection_again() {
    assert!(loaded("  - connections: closed\n").is_ok());
    for mode in ["accept", "refuse", "closed"] {
        let problem = problem_of(&format!(
            "  - connections: closed\n  - connections: {mode}\n"
        ));
        assert!(
            matches!(&problem, Problem::Misplaced { step: 2, reason } if reason.contains("closed")),
            "{mode}: {problem:?}"
        );
    }
}

#[test]
fn an_absence_is_refused_when_an_advance_came_after_the_step_that_gave_it_its_chance() {
    let problem = problem_of(
        "  - command: {cmd: asleep, with: {wait: sdk-reattach-backoff}}\n    label: slept\n  - command: {cmd: advance, with: {ms: 49}}\n  - expect_none: {after: slept, rpc: Attach}\n",
    );
    assert!(
        matches!(&problem, Problem::AbsenceAcrossAnAdvance { step: 3, after } if after == "slept"),
        "{problem:?}"
    );
}

#[test]
fn an_absence_is_read_after_the_step_that_followed_the_last_advance() {
    let scenario = loaded(
        "  - command: {cmd: advance, with: {ms: 49}}\n  - command: {cmd: waits}\n    label: waited\n  - expect_none: {after: waited, rpc: Attach}\n",
    );
    assert!(scenario.is_ok(), "{scenario:?}");
}

#[test]
fn a_send_with_a_raw_enum_of_a_number_the_proto_names_is_refused_at_load() {
    let problem = problem_of(
        "  - accept: {rpc: Invoke, as: s1}\n  - send: {to: s1, frame: {final: {outcome: {code: {$raw_enum: 1}}}}}\n",
    );
    assert_eq!(
        problem.to_string(),
        "step 2: the frame is no `ostrel.gateway.v1.InvokeServerFrame`: `final.outcome.code` is `OK` for 1: write the name, `$raw_enum` is only for a number the enum does not name"
    );
}

#[test]
fn a_send_with_a_raw_enum_of_a_number_the_proto_does_not_name_loads() {
    let scenario = loaded(
        "  - accept: {rpc: Invoke, as: s1}\n  - send: {to: s1, frame: {final: {outcome: {code: {$raw_enum: 99}, executed: {$raw_enum: 40}}}}}\n",
    );
    assert!(scenario.is_ok(), "{scenario:?}");
}

#[test]
fn a_send_with_an_unset_field_loads_and_one_with_a_false_unset_is_refused() {
    assert!(
        loaded("  - accept: {rpc: Invoke, as: s1}\n  - send: {to: s1, frame: {final: {outcome: {$unset: true}}}}\n").is_ok()
    );
    let problem = problem_of(
        "  - accept: {rpc: Invoke, as: s1}\n  - send: {to: s1, frame: {final: {outcome: {$unset: false}}}}\n",
    );
    assert_eq!(
        problem.to_string(),
        "step 2: the frame is no `ostrel.gateway.v1.InvokeServerFrame`: `$unset` on `final.outcome` takes `true` and nothing beside it"
    );
}

const CALL_STATUS: &str = "ostrel.gateway.v1.CallStatus";

fn reply_of(message: &str) -> String {
    format!("  - accept: {{rpc: GetCall, as: g1}}\n  - reply: {{to: g1, message: {message}}}\n")
}

#[test]
fn a_reply_with_a_bare_number_on_an_enum_field_is_refused_at_load() {
    assert_eq!(
        problem_of(&reply_of("{state: 99}")).to_string(),
        format!(
            "step 2: the frame is no `{CALL_STATUS}`: `state` holds the bare number 99: write `{{$raw_enum: 99}}` for a number the enum does not name"
        )
    );
    assert_eq!(
        problem_of(&reply_of("{state: 4}")).to_string(),
        format!(
            "step 2: the frame is no `{CALL_STATUS}`: `state` is `RUNNING` for 4: write the name, a bare number is not accepted on an enum field"
        )
    );
}

#[test]
fn a_reply_with_a_raw_enum_is_checked_like_a_sent_frame() {
    assert_eq!(
        problem_of(&reply_of("{state: {$raw_enum: 4}}")).to_string(),
        format!(
            "step 2: the frame is no `{CALL_STATUS}`: `state` is `RUNNING` for 4: write the name, `$raw_enum` is only for a number the enum does not name"
        )
    );
    assert!(loaded(&reply_of("{state: {$raw_enum: 99}}")).is_ok());
    assert!(loaded(&reply_of("{state: RUNNING, outcome: {$unset: true}}")).is_ok());
}

#[test]
fn a_reply_with_a_field_the_message_does_not_have_is_refused_at_load() {
    assert_eq!(
        problem_of(&reply_of("{nope: 1}")).to_string(),
        format!("step 2: the frame is no `{CALL_STATUS}`: `nope` is no field of `{CALL_STATUS}`")
    );
}

#[test]
fn a_send_with_a_field_the_message_does_not_have_is_refused_at_load() {
    assert_eq!(
        problem_of(
            "  - accept: {rpc: Invoke, as: s1}\n  - send: {to: s1, frame: {final: {outcome: {nope: {$raw_enum: 99}}}}}\n"
        )
        .to_string(),
        "step 2: the frame is no `ostrel.gateway.v1.InvokeServerFrame`: `final.outcome.nope` is no field of `ostrel.gateway.v1.Outcome`"
    );
}

#[test]
fn a_send_with_a_bare_number_on_an_enum_field_is_refused_at_load() {
    assert_eq!(
        problem_of(
            "  - accept: {rpc: Invoke, as: s1}\n  - send: {to: s1, frame: {final: {outcome: {code: 99}}}}\n"
        )
        .to_string(),
        "step 2: the frame is no `ostrel.gateway.v1.InvokeServerFrame`: `final.outcome.code` holds the bare number 99: write `{$raw_enum: 99}` for a number the enum does not name"
    );
}

#[test]
fn a_token_reply_body_takes_no_form_because_it_is_literal_json() {
    for body in [
        "{$raw_enum: 1}",
        "{access_token: {$unset: true}}",
        "{nested: [{deep: {$raw_enum: 1}}]}",
    ] {
        assert_eq!(
            problem_of(&format!(
                "  - accept: {{rpc: Token, as: t1}}\n  - reply: {{to: t1, http_status: 200, body: {body}}}\n"
            ))
            .to_string(),
            "step 2: the body of a token reply is literal JSON and takes no `$raw_enum` or `$unset`",
            "{body}"
        );
    }
    assert!(
        loaded(
            "  - accept: {rpc: Token, as: t1}\n  - reply: {to: t1, http_status: 200, body: {access_token: tok-1}}\n"
        )
        .is_ok()
    );
}

#[test]
fn the_client_frames_of_a_raw_invoke_are_checked_at_load() {
    let raw_invoke = |send: &str| {
        format!("  - command: {{cmd: raw_invoke, with: {{rpc: Invoke, send: {send}}}}}\n")
    };
    assert_eq!(
        problem_of(&raw_invoke("[{header: {op: x, nope: 1}}]")).to_string(),
        "step 1: the frame is no `ostrel.gateway.v1.InvokeClientFrame`: `header.nope` is no field of `ostrel.gateway.v1.CallHeader`"
    );
    assert_eq!(
        problem_of(&raw_invoke(
            "[{header: {op: x}}, {credits: {items: {$raw_enum: 1}}}]"
        ))
        .to_string(),
        "step 1: the frame is no `ostrel.gateway.v1.InvokeClientFrame`: `credits.items` is no enum field, so `$raw_enum` cannot be written on it"
    );
    assert!(loaded(&raw_invoke("[{header: {op: x}}, {credits: {items: 2}}]")).is_ok());
}

#[test]
fn a_command_other_than_a_raw_invoke_keeps_its_arguments_unread() {
    assert!(loaded("  - command: {cmd: call, with: {send: [{nope: {$raw_enum: 1}}]}}\n").is_ok());
}
