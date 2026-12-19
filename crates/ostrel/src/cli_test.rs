use super::*;

#[test]
fn the_signing_algorithms_are_the_two_a_gateway_token_is_signed_with() {
    assert_eq!(
        token_signing_algorithm("EdDSA"),
        Ok(TokenSigningAlgorithm::EdDsa)
    );
    assert_eq!(
        token_signing_algorithm("ES256"),
        Ok(TokenSigningAlgorithm::Es256)
    );
}

#[test]
fn an_algorithm_no_gateway_token_is_signed_with_is_refused_by_name() {
    assert_eq!(
        token_signing_algorithm("RS256"),
        Err("a signing key is EdDSA or ES256, not `RS256`".to_owned())
    );
    assert_eq!(
        token_signing_algorithm("eddsa"),
        Err("a signing key is EdDSA or ES256, not `eddsa`".to_owned())
    );
}

#[test]
fn every_log_level_names_its_filter() {
    assert_eq!(LogLevel::Trace.filter(), LevelFilter::TRACE);
    assert_eq!(LogLevel::Debug.filter(), LevelFilter::DEBUG);
    assert_eq!(LogLevel::Info.filter(), LevelFilter::INFO);
    assert_eq!(LogLevel::Warn.filter(), LevelFilter::WARN);
    assert_eq!(LogLevel::Error.filter(), LevelFilter::ERROR);
}

#[test]
fn dev_is_a_subcommand_of_its_own() {
    let cli = Cli::try_parse_from(["ostrel", "dev"]).expect("dev parses");

    assert!(matches!(
        cli.command,
        Command::Dev {
            control_bind: None,
            data_bind: None
        }
    ));
}

#[test]
fn dev_reads_the_global_config_flag() {
    let cli = Cli::try_parse_from(["ostrel", "--config", "mine.yaml", "dev"]).expect("dev parses");

    assert_eq!(cli.config, PathBuf::from("mine.yaml"));
}

#[test]
fn serve_has_no_flag_that_selects_dev_mode() {
    for flag in ["--dev", "--permissive", "--no-auth", "--insecure"] {
        let refused = Cli::try_parse_from(["ostrel", "serve", flag])
            .expect_err("serve takes no such flag")
            .kind();

        assert_eq!(refused, clap::error::ErrorKind::UnknownArgument, "{flag}");
    }
}

#[test]
fn dev_takes_no_flag_that_loosens_it() {
    for flag in ["--bind", "--public", "--backend", "--no-banner"] {
        let refused = Cli::try_parse_from(["ostrel", "dev", flag])
            .expect_err("dev takes no such flag")
            .kind();

        assert_eq!(refused, clap::error::ErrorKind::UnknownArgument, "{flag}");
    }
}

#[test]
fn dev_takes_a_control_bind() {
    let cli = Cli::try_parse_from(["ostrel", "dev", "--control-bind", "0.0.0.0:7791"])
        .expect("dev parses");

    let Command::Dev { control_bind, .. } = cli.command else {
        panic!("a dev command");
    };
    assert_eq!(
        control_bind,
        Some("0.0.0.0:7791".parse().expect("an address"))
    );
}

#[test]
fn a_control_bind_that_is_no_address_is_refused_with_why() {
    let refused =
        Cli::try_parse_from(["ostrel", "dev", "--control-bind", "7791"]).expect_err("no host");

    assert_eq!(refused.kind(), clap::error::ErrorKind::ValueValidation);
    assert!(
        refused
            .to_string()
            .contains("`7791` has no port; expected host:port"),
        "{refused}"
    );
}

#[test]
fn serve_takes_no_control_bind() {
    let refused = Cli::try_parse_from(["ostrel", "serve", "--control-bind", "0.0.0.0:7791"])
        .expect_err("serve takes no such flag")
        .kind();

    assert_eq!(refused, clap::error::ErrorKind::UnknownArgument);
}

#[test]
fn dev_takes_a_data_bind() {
    let cli =
        Cli::try_parse_from(["ostrel", "dev", "--data-bind", "0.0.0.0:7701"]).expect("dev parses");

    let Command::Dev { data_bind, .. } = cli.command else {
        panic!("a dev command");
    };
    assert_eq!(data_bind, Some("0.0.0.0:7701".parse().expect("an address")));
}

#[test]
fn a_data_bind_that_is_no_address_is_refused_with_why() {
    let refused =
        Cli::try_parse_from(["ostrel", "dev", "--data-bind", "7701"]).expect_err("no host");

    assert_eq!(refused.kind(), clap::error::ErrorKind::ValueValidation);
    assert!(
        refused
            .to_string()
            .contains("`7701` has no port; expected host:port"),
        "{refused}"
    );
}

#[test]
fn serve_takes_no_data_bind() {
    let refused = Cli::try_parse_from(["ostrel", "serve", "--data-bind", "0.0.0.0:7701"])
        .expect_err("serve takes no such flag")
        .kind();

    assert_eq!(refused, clap::error::ErrorKind::UnknownArgument);
}
