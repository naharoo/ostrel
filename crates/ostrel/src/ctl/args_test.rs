use super::*;

use clap::Parser as _;

use crate::cli::{Cli, Command};

fn parsed(arguments: &[&str]) -> Result<CtlArgs, String> {
    Cli::try_parse_from(std::iter::once("ostrel").chain(arguments.iter().copied()))
        .map(|cli| match cli.command {
            Command::Ctl(args) => args,
            other => panic!("not a ctl command: {other:?}"),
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
