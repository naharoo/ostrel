use super::*;

use clap::Parser as _;

use crate::cli::{Cli, Command};

fn parsed(arguments: &[&str]) -> Result<CtlArgs, String> {
    Cli::try_parse_from(std::iter::once("ostrel").chain(arguments.iter().copied()))
        .map(|cli| {
            let Command::Ctl(args) = cli.command else {
                panic!("not a ctl command");
            };
            args
        })
        .map_err(|usage| usage.to_string())
}

#[test]
fn the_default_output_is_a_table() {
    let args = parsed(&["ctl", "nodes", "list"]).expect("parses");

    assert_eq!(args.output, Output::Table);
    assert_eq!(
        args.command,
        CtlCommand::Nodes {
            command: NodesCommand::List(ListArgs { limit: None })
        }
    );
}

#[test]
fn the_three_outputs_are_named_as_the_spec_names_them() {
    for (name, output) in [
        ("table", Output::Table),
        ("json", Output::Json),
        ("yaml", Output::Yaml),
    ] {
        assert_eq!(
            parsed(&["ctl", "--output", name, "nodes", "list"])
                .expect("parses")
                .output,
            output
        );
    }
}

#[test]
fn an_output_the_spec_does_not_name_is_refused_with_the_ones_it_does() {
    assert_eq!(
        parsed(&["ctl", "--output", "xml", "nodes", "list"]),
        Err("error: invalid value 'xml' for '--output <OUTPUT>'\n  [possible values: table, json, yaml]\n\n  tip: a similar value exists: 'yaml'\n\nFor more information, try '--help'.\n".to_owned())
    );
}

#[test]
fn a_limit_is_one_to_five_hundred() {
    assert_eq!(
        parsed(&["ctl", "nodes", "list", "--limit", "500"])
            .expect("parses")
            .command,
        CtlCommand::Nodes {
            command: NodesCommand::List(ListArgs { limit: Some(500) })
        }
    );
    assert_eq!(
        parsed(&["ctl", "nodes", "list", "--limit", "1"])
            .expect("parses")
            .command,
        CtlCommand::Nodes {
            command: NodesCommand::List(ListArgs { limit: Some(1) })
        }
    );
}

#[test]
fn a_limit_outside_one_to_five_hundred_is_refused() {
    for limit in ["0", "501"] {
        assert_eq!(
            parsed(&["ctl", "nodes", "list", "--limit", limit]),
            Err(format!(
                "error: invalid value '{limit}' for '--limit <LIMIT>': {limit} is not in 1..=500\n\nFor more information, try '--help'.\n"
            )),
        );
    }
}

#[test]
fn a_limit_that_is_not_a_number_is_refused() {
    assert_eq!(
        parsed(&["ctl", "nodes", "list", "--limit", "many"]),
        Err("error: invalid value 'many' for '--limit <LIMIT>': invalid digit found in string\n\nFor more information, try '--help'.\n".to_owned())
    );
}

#[test]
fn config_get_takes_no_argument() {
    assert_eq!(
        parsed(&["ctl", "config", "get"]).expect("parses").command,
        CtlCommand::Config {
            command: ConfigCommand::Get
        }
    );
    assert!(parsed(&["ctl", "config", "get", "extra"]).is_err());
}

#[test]
fn a_group_without_its_verb_is_a_usage_error() {
    assert!(parsed(&["ctl", "nodes"]).is_err());
    assert!(parsed(&["ctl"]).is_err());
}

#[test]
fn contracts_take_the_verbs_of_the_spec() {
    let revisions = |command| CtlCommand::Contracts { command };

    assert_eq!(
        parsed(&["ctl", "contracts", "get", "a.b"])
            .expect("parses")
            .command,
        revisions(ContractsCommand::Get {
            package: "a.b".to_owned()
        })
    );
    assert_eq!(
        parsed(&["ctl", "contracts", "revisions", "a.b", "--limit", "5"])
            .expect("parses")
            .command,
        revisions(ContractsCommand::Revisions {
            package: "a.b".to_owned(),
            list: ListArgs { limit: Some(5) }
        })
    );
    assert_eq!(
        parsed(&["ctl", "contracts", "diff", "a.b", "3", "2"])
            .expect("parses")
            .command,
        revisions(ContractsCommand::Diff {
            package: "a.b".to_owned(),
            revision: 3,
            against: 2
        })
    );
    assert_eq!(
        parsed(&["ctl", "contracts", "delete", "a.b"])
            .expect("parses")
            .command,
        revisions(ContractsCommand::Delete {
            package: "a.b".to_owned()
        })
    );
    assert_eq!(
        parsed(&["ctl", "contracts", "list"])
            .expect("parses")
            .command,
        revisions(ContractsCommand::List(ListArgs { limit: None }))
    );
}

#[test]
fn ops_take_list_and_get() {
    assert_eq!(
        parsed(&["ctl", "ops", "get", "a.b/C"])
            .expect("parses")
            .command,
        CtlCommand::Ops {
            command: OpsCommand::Get {
                op: "a.b/C".to_owned()
            }
        }
    );
    assert_eq!(
        parsed(&["ctl", "ops", "list"]).expect("parses").command,
        CtlCommand::Ops {
            command: OpsCommand::List(ListArgs { limit: None })
        }
    );
}

#[test]
fn a_name_that_is_empty_is_refused() {
    for arguments in [
        ["ctl", "contracts", "get", ""],
        ["ctl", "contracts", "delete", ""],
        ["ctl", "ops", "get", ""],
    ] {
        let refused = parsed(&arguments).expect_err("an empty name");
        let value = if arguments[1] == "ops" {
            "<OP>"
        } else {
            "<PACKAGE>"
        };

        assert_eq!(
            refused,
            format!(
                "error: a value is required for '{value}' but none was supplied\n\nFor more information, try '--help'.\n"
            ),
        );
    }
}

#[test]
fn a_revision_below_one_or_not_a_number_is_refused() {
    assert_eq!(
        parsed(&["ctl", "contracts", "diff", "a.b", "0", "1"]),
        Err("error: invalid value '0' for '<REVISION>': 0 is not in 1..=4294967295\n\nFor more information, try '--help'.\n".to_owned())
    );
    assert_eq!(
        parsed(&["ctl", "contracts", "diff", "a.b", "3", "x"]),
        Err("error: invalid value 'x' for '<AGAINST>': invalid digit found in string\n\nFor more information, try '--help'.\n".to_owned())
    );
}

#[test]
fn a_diff_needs_both_revisions() {
    assert!(parsed(&["ctl", "contracts", "diff", "a.b", "3"]).is_err());
}

fn parsed_command(arguments: &[&str]) -> CtlCommand {
    parsed(arguments).expect("parses").command
}

#[test]
fn registrations_take_a_filter_by_op_and_by_group_and_a_deregister_by_id() {
    assert_eq!(
        parsed_command(&[
            "ctl",
            "registrations",
            "list",
            "--op",
            "a.b/C",
            "--group",
            "g"
        ]),
        CtlCommand::Registrations {
            command: RegistrationsCommand::List {
                op: Some("a.b/C".to_owned()),
                group: Some("g".to_owned()),
                list: ListArgs { limit: None }
            }
        }
    );
    assert_eq!(
        parsed_command(&["ctl", "registrations", "deregister", "r_1"]),
        CtlCommand::Registrations {
            command: RegistrationsCommand::Deregister {
                reg_id: "r_1".to_owned()
            }
        }
    );
}

#[test]
fn calls_list_takes_a_state_in_either_case_and_refuses_one_that_is_not_a_state() {
    let state = |name: &str| {
        let CtlCommand::Calls {
            command: CallsCommand::List { state, .. },
        } = parsed_command(&["ctl", "calls", "list", "--state", name])
        else {
            panic!("not a calls list");
        };
        state
    };

    assert_eq!(state("RUNNING"), Some(CallState::Running));
    assert_eq!(state("running"), Some(CallState::Running));
    assert_eq!(state("non_terminal"), Some(CallState::NonTerminal));
    assert_eq!(
        parsed(&["ctl", "calls", "list", "--state", "stuck"]),
        Err("error: invalid value 'stuck' for '--state <STATE>'\n  [possible values: ADMITTED, WAITING, QUEUED, RUNNING, BACKOFF, COMPLETED, NON_TERMINAL]\n\nFor more information, try '--help'.\n".to_owned())
    );
}

#[test]
fn a_cancel_takes_a_call_id_and_a_reason_and_needs_both() {
    assert_eq!(
        parsed_command(&["ctl", "calls", "cancel", "c_1", "--reason", "why"]),
        CtlCommand::Calls {
            command: CallsCommand::Cancel {
                call_id: "c_1".to_owned(),
                reason: "why".to_owned()
            }
        }
    );
    assert!(parsed(&["ctl", "calls", "cancel", "c_1"]).is_err());
    assert!(parsed(&["ctl", "calls", "cancel", "--reason", "why"]).is_err());
}

#[test]
fn a_reason_is_between_one_and_two_hundred_and_fifty_six_characters() {
    let of = |reason: &str| parsed(&["ctl", "calls", "cancel", "c_1", "--reason", reason]);
    let longest = "é".repeat(256);
    let too_long = "é".repeat(257);

    assert!(of(&longest).is_ok());
    assert_eq!(
        of(&too_long),
        Err(format!(
            "error: invalid value '{too_long}' for '--reason <REASON>': the reason is 257 characters; at most 256 are accepted\n\nFor more information, try '--help'.\n"
        ))
    );
    assert_eq!(
        of(""),
        Err("error: invalid value '' for '--reason <REASON>': the reason is empty\n\nFor more information, try '--help'.\n".to_owned())
    );
}

#[test]
fn a_bulk_cancel_takes_any_filters_and_asks_once_unless_given_all() {
    assert_eq!(
        parsed_command(&[
            "ctl",
            "calls",
            "cancel-bulk",
            "--op",
            "a",
            "--client-id",
            "c",
            "--tenant",
            "t",
            "--state",
            "queued",
            "--reason",
            "r",
            "--all"
        ]),
        CtlCommand::Calls {
            command: CallsCommand::CancelBulk {
                op: Some("a".to_owned()),
                client_id: Some("c".to_owned()),
                tenant: Some("t".to_owned()),
                state: Some(CallState::Queued),
                reason: "r".to_owned(),
                all: true
            }
        }
    );
    assert_eq!(
        parsed_command(&["ctl", "calls", "cancel-bulk", "--reason", "r"]),
        CtlCommand::Calls {
            command: CallsCommand::CancelBulk {
                op: None,
                client_id: None,
                tenant: None,
                state: None,
                reason: "r".to_owned(),
                all: false
            }
        }
    );
}

#[test]
fn dedup_get_needs_op_scope_and_key_each_non_empty() {
    assert_eq!(
        parsed_command(&[
            "ctl", "dedup", "get", "--op", "a", "--scope", "s", "--key", "k"
        ]),
        CtlCommand::Dedup {
            command: DedupCommand::Get {
                op: "a".to_owned(),
                scope: "s".to_owned(),
                key: "k".to_owned()
            }
        }
    );
    assert!(parsed(&["ctl", "dedup", "get", "--op", "a", "--scope", "s"]).is_err());
    assert_eq!(
        parsed(&["ctl", "dedup", "get", "--op", "a", "--scope", "", "--key", "k"]),
        Err("error: a value is required for '--scope <SCOPE>' but none was supplied\n\nFor more information, try '--help'.\n".to_owned())
    );
}

#[test]
fn audit_list_takes_a_since_in_the_duration_grammar_of_the_config() {
    assert_eq!(
        parsed_command(&["ctl", "audit", "list", "--since", "1h30m"]),
        CtlCommand::Audit {
            command: AuditCommand::List {
                since: Some(ConfigDuration::from_mins(90)),
                list: ListArgs { limit: None }
            }
        }
    );
}

#[test]
fn a_since_that_is_not_a_duration_is_refused_with_the_config_s_words() {
    assert_eq!(
        parsed(&["ctl", "audit", "list", "--since", "5"]),
        Err("error: invalid value '5' for '--since <SINCE>': duration `5` has no unit; use ms, s, m, h or d, as in \"30s\"\n\nFor more information, try '--help'.\n".to_owned())
    );
    assert_eq!(
        parsed(&["ctl", "audit", "list", "--since", "1m1h"]),
        Err("error: invalid value '1m1h' for '--since <SINCE>': unit `h` in duration `1m1h` must come before smaller units\n\nFor more information, try '--help'.\n".to_owned())
    );
}

#[test]
fn the_three_session_commands_take_no_arguments() {
    for (name, command) in [
        ("login", CtlCommand::Login),
        ("logout", CtlCommand::Logout),
        ("whoami", CtlCommand::Whoami),
    ] {
        assert_eq!(parsed(&["ctl", name]).expect("parses").command, command);
    }
}

#[test]
fn a_session_command_refuses_an_argument() {
    let refusal = parsed(&["ctl", "login", "extra"]).unwrap_err();

    assert!(
        refusal.starts_with("error: unexpected argument 'extra' found"),
        "{refusal}"
    );
}
