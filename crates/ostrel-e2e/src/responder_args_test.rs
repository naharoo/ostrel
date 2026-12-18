use super::*;

fn args() -> ResponderArgs {
    ResponderArgs {
        instance_label: None,
        endpoint: "http://127.0.0.1:7700".to_owned(),
        client_id: "e2e-client".to_owned(),
        secret: "e2e-secret".to_owned(),
        group: "warehouse".to_owned(),
        capacity: 4,
        drain_timeout_ms: 2_500,
        shipping: true,
        broadcast: true,
        notices: true,
        feed: true,
        token_endpoint: None,
        clock_ahead_ms: 0,
        second_group: None,
        group_label_key: None,
    }
}

#[test]
fn arguments_read_back_from_the_command_line_that_was_written_from_them() {
    assert_eq!(ResponderArgs::parse(args().to_args()), Ok(args()));
}

#[test]
fn a_token_endpoint_other_than_the_endpoints_own_reads_back_from_the_command_line() {
    let apart = ResponderArgs {
        token_endpoint: Some("http://127.0.0.1:7701/oauth2/token".to_owned()),
        ..args()
    };

    assert_eq!(ResponderArgs::parse(apart.to_args()), Ok(apart));
}

#[test]
fn a_clock_that_runs_ahead_reads_back_from_the_command_line() {
    let ahead = ResponderArgs {
        clock_ahead_ms: 720_000,
        ..args()
    };

    assert_eq!(ResponderArgs::parse(ahead.to_args()), Ok(ahead));
}

#[test]
fn a_clock_that_runs_behind_reads_back_from_the_command_line_as_a_negative_offset() {
    let behind = ResponderArgs {
        clock_ahead_ms: -3_600_000,
        ..args()
    };

    assert!(
        behind
            .to_args()
            .windows(2)
            .any(|pair| pair == ["--clock-ahead-ms", "-3600000"])
    );
    assert_eq!(ResponderArgs::parse(behind.to_args()), Ok(behind));
}

#[test]
fn registrations_labelled_by_their_group_read_back_from_the_command_line() {
    let labelled = ResponderArgs {
        group_label_key: Some("zone".to_owned()),
        ..args()
    };

    assert_eq!(ResponderArgs::parse(labelled.to_args()), Ok(labelled));
}

#[test]
fn a_responder_labels_no_registration_when_the_command_line_names_no_label_key() {
    let line = args().to_args();

    assert!(!line.contains(&"--group-label-key".to_owned()));
    assert_eq!(
        ResponderArgs::parse(line).map(|parsed| parsed.group_label_key),
        Ok(None)
    );
}

#[test]
fn a_second_group_reads_back_from_the_command_line() {
    let twice = ResponderArgs {
        second_group: Some("cold-store".to_owned()),
        ..args()
    };

    assert_eq!(ResponderArgs::parse(twice.to_args()), Ok(twice));
}

#[test]
fn a_responder_serves_one_group_when_the_command_line_names_no_second_group() {
    assert!(!args().to_args().contains(&"--second-group".to_owned()));
}

#[test]
fn a_responder_reads_the_time_as_it_is_when_the_command_line_names_no_clock_offset() {
    assert!(!args().to_args().contains(&"--clock-ahead-ms".to_owned()));
}

#[test]
fn a_clock_offset_of_zero_is_not_written_to_the_command_line() {
    let line = args().to_args();

    assert_eq!(
        ResponderArgs::parse(line.clone()).map(|parsed| parsed.clock_ahead_ms),
        Ok(0)
    );
    assert!(!line.contains(&"--clock-ahead-ms".to_owned()));
}

#[test]
fn a_clock_offset_that_is_not_a_number_is_refused() {
    let mut line = args().to_args();
    line.extend(["--clock-ahead-ms".to_owned(), "soon".to_owned()]);

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::NotANumber {
            flag: "--clock-ahead-ms",
            value: "soon".to_owned()
        })
    );
}

#[test]
fn a_responder_asks_the_endpoint_for_tokens_when_the_command_line_names_no_other_place() {
    assert!(!args().to_args().contains(&"--token-endpoint".to_owned()));
}

#[test]
fn the_drain_timeout_is_five_seconds_when_the_command_line_names_none() {
    let line: Vec<String> = args().to_args().into_iter().take(10).collect();

    assert_eq!(
        ResponderArgs::parse(line).map(|parsed| parsed.drain_timeout_ms),
        Ok(5_000)
    );
}

#[test]
fn an_unknown_flag_is_refused_by_name() {
    assert_eq!(
        ResponderArgs::parse(["--frobnicate".to_owned(), "1".to_owned()]),
        Err(ArgsError::Unknown("--frobnicate".to_owned()))
    );
}

#[test]
fn a_flag_with_no_value_is_refused_by_name() {
    assert_eq!(
        ResponderArgs::parse(["--group".to_owned()]),
        Err(ArgsError::NoValue("--group".to_owned()))
    );
}

#[test]
fn a_capacity_that_is_not_a_number_is_refused() {
    assert_eq!(
        ResponderArgs::parse(["--capacity".to_owned(), "many".to_owned()]),
        Err(ArgsError::NotANumber {
            flag: "--capacity",
            value: "many".to_owned(),
        })
    );
}

#[test]
fn a_command_line_without_a_group_is_refused() {
    let line: Vec<String> = args()
        .to_args()
        .chunks(2)
        .filter(|pair| pair[0] != "--group")
        .flatten()
        .cloned()
        .collect();

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::Missing("--group"))
    );
}

#[test]
fn a_responder_serves_no_shipping_when_the_command_line_does_not_ask() {
    let line: Vec<String> = args().to_args().into_iter().take(12).collect();

    assert_eq!(
        ResponderArgs::parse(line).map(|parsed| parsed.shipping),
        Ok(false)
    );
}

#[test]
fn a_shipping_flag_that_is_not_a_boolean_is_refused() {
    let mut line = args().to_args();
    line.truncate(12);
    line.extend(["--shipping".to_owned(), "maybe".to_owned()]);

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::NotABoolean {
            flag: "--shipping",
            value: "maybe".to_owned()
        })
    );
}

#[test]
fn a_responder_serves_no_broadcast_when_the_command_line_does_not_ask() {
    let line: Vec<String> = args().to_args().into_iter().take(12).collect();

    assert_eq!(
        ResponderArgs::parse(line).map(|parsed| parsed.broadcast),
        Ok(false)
    );
}

#[test]
fn a_broadcast_flag_that_is_not_a_boolean_is_refused() {
    let mut line = args().to_args();
    line.truncate(12);
    line.extend(["--broadcast".to_owned(), "maybe".to_owned()]);

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::NotABoolean {
            flag: "--broadcast",
            value: "maybe".to_owned()
        })
    );
}

#[test]
fn a_responder_serves_no_notices_when_the_command_line_names_none() {
    let line: Vec<String> = args()
        .to_args()
        .into_iter()
        .take(10)
        .chain(["--broadcast".to_owned(), "true".to_owned()])
        .collect();

    assert_eq!(
        ResponderArgs::parse(line).map(|parsed| parsed.notices),
        Ok(false)
    );
}

#[test]
fn a_notices_flag_that_is_neither_true_nor_false_is_refused() {
    let mut line = args().to_args();
    line.extend(["--notices".to_owned(), "maybe".to_owned()]);

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::NotABoolean {
            flag: "--notices",
            value: "maybe".to_owned()
        })
    );
}

#[test]
fn the_manual_clock_a_responder_follows_reads_back_from_the_command_line() {
    let clock = FollowedClock {
        file: "/tmp/cluster/clock-offset".to_owned(),
        token: "launch-1".to_owned(),
    };
    let mut line = args().to_args();
    line.extend(clock.to_args());

    assert_eq!(
        ResponderArgs::parse_following(line),
        Ok((args(), Some(clock)))
    );
}

#[test]
fn a_responder_follows_no_manual_clock_when_the_command_line_names_none() {
    let line = args().to_args();

    assert!(!line.contains(&"--clock-file".to_owned()));
    assert!(!line.contains(&"--clock-token".to_owned()));
    assert_eq!(ResponderArgs::parse_following(line), Ok((args(), None)));
}

#[test]
fn a_clock_file_without_a_token_to_acknowledge_under_is_refused_and_so_is_a_token_without_a_file() {
    let mut without_token = args().to_args();
    without_token.extend(["--clock-file".to_owned(), "/tmp/clock-offset".to_owned()]);
    let mut without_file = args().to_args();
    without_file.extend(["--clock-token".to_owned(), "launch-1".to_owned()]);

    assert_eq!(
        ResponderArgs::parse_following(without_token),
        Err(ArgsError::Missing("--clock-token"))
    );
    assert_eq!(
        ResponderArgs::parse_following(without_file),
        Err(ArgsError::Missing("--clock-file"))
    );
}

#[test]
fn a_command_line_that_names_a_manual_clock_is_no_line_of_a_responder_on_the_runtimes_clock() {
    let mut line = args().to_args();
    line.extend(
        FollowedClock {
            file: "/tmp/clock-offset".to_owned(),
            token: "launch-1".to_owned(),
        }
        .to_args(),
    );

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::Unknown("--clock-file".to_owned()))
    );
}

#[test]
fn a_responder_serves_no_feed_when_the_command_line_names_none() {
    let line: Vec<String> = args()
        .to_args()
        .into_iter()
        .take(10)
        .chain(["--broadcast".to_owned(), "true".to_owned()])
        .collect();

    assert_eq!(
        ResponderArgs::parse(line).map(|parsed| parsed.feed),
        Ok(false)
    );
}

#[test]
fn a_feed_flag_that_is_neither_true_nor_false_is_refused() {
    let mut line = args().to_args();
    line.extend(["--feed".to_owned(), "maybe".to_owned()]);

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::NotABoolean {
            flag: "--feed",
            value: "maybe".to_owned()
        })
    );
}

#[test]
fn an_instance_label_reads_back_from_the_command_line_and_is_absent_without_one() {
    let labelled = ResponderArgs {
        instance_label: Some(("zone".to_owned(), "b".to_owned())),
        ..args()
    };

    assert!(
        labelled
            .to_args()
            .windows(2)
            .any(|pair| pair == ["--instance-label", "zone=b"])
    );
    assert_eq!(ResponderArgs::parse(labelled.to_args()), Ok(labelled));
    assert!(!args().to_args().contains(&"--instance-label".to_owned()));
}

#[test]
fn an_instance_label_without_a_value_is_refused() {
    let mut line = args().to_args();
    line.extend(["--instance-label".to_owned(), "zone".to_owned()]);

    assert_eq!(
        ResponderArgs::parse(line),
        Err(ArgsError::NotALabel {
            value: "zone".to_owned()
        })
    );
}
