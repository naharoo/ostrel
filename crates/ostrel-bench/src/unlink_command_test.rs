use ostrel_e2e::redis::Redis;

use super::{UnlinkArgs, UnlinkArgsError, UnlinkCommandError, run};
use crate::prefix_unlink::UnlinkError;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn env_of(name: &'static str, value: Option<String>) -> impl Fn(&str) -> Option<String> {
    move |asked| if asked == name { value.clone() } else { None }
}

#[test]
fn both_flags_are_read_in_either_order() {
    let wanted = UnlinkArgs {
        url_env: "URL".to_owned(),
        key_prefix: "ostrel:".to_owned(),
    };
    for args in [
        ["--backend-url-env", "URL", "--key-prefix", "ostrel:"],
        ["--key-prefix", "ostrel:", "--backend-url-env", "URL"],
    ] {
        assert_eq!(UnlinkArgs::parse(words(&args)), Ok(wanted.clone()));
    }
}

#[test]
fn an_empty_prefix_is_a_value_and_is_left_to_the_unlink_to_refuse() {
    let parsed = UnlinkArgs::parse(words(&["--backend-url-env", "URL", "--key-prefix", ""]));
    assert_eq!(parsed.map(|args| args.key_prefix), Ok(String::new()));
}

#[test]
fn every_malformed_command_line_is_refused_by_name() {
    let cases: [(&[&str], &str); 6] = [
        (&[], "`--backend-url-env` is not given"),
        (&["--backend-url-env", "URL"], "`--key-prefix` is not given"),
        (&["--key-prefix", "p:"], "`--backend-url-env` is not given"),
        (
            &["--backend-url-env", "URL", "--key-prefix"],
            "`--key-prefix` needs a value",
        ),
        (
            &[
                "--backend-url-env",
                "A",
                "--backend-url-env",
                "B",
                "--key-prefix",
                "p:",
            ],
            "`--backend-url-env` is given twice",
        ),
        (
            &[
                "--backend-url-env",
                "URL",
                "--key-prefix",
                "p:",
                "--force",
                "1",
            ],
            "`--force` is not an argument of unlink",
        ),
    ];
    for (args, message) in cases {
        let refused = UnlinkArgs::parse(words(args)).expect_err("the command line is refused");
        assert_eq!(refused.to_string(), message, "{args:?}");
    }
}

#[test]
fn a_flag_the_unlink_does_not_know_is_unknown() {
    let refused = UnlinkArgs::parse(words(&["--url", "x"]));
    assert_eq!(refused, Err(UnlinkArgsError::Unknown("--url".to_owned())));
}

#[tokio::test]
async fn a_variable_that_is_unset_is_refused_by_name() {
    let refused = run(
        words(&["--backend-url-env", "THE_URL", "--key-prefix", "p:"]),
        &env_of("THE_URL", None),
    )
    .await
    .expect_err("an unset variable is refused");
    assert!(matches!(refused, UnlinkCommandError::UrlUnreadable(ref name) if name == "THE_URL"));
    assert_eq!(
        refused.to_string(),
        "the variable `THE_URL` holds no Backend url: it is unset or empty"
    );
}

#[tokio::test]
async fn a_variable_that_is_empty_is_refused_by_name() {
    let refused = run(
        words(&["--backend-url-env", "THE_URL", "--key-prefix", "p:"]),
        &env_of("THE_URL", Some(String::new())),
    )
    .await
    .expect_err("an empty variable is refused");
    assert_eq!(
        refused.to_string(),
        "the variable `THE_URL` holds no Backend url: it is unset or empty"
    );
}

#[tokio::test]
async fn a_value_that_is_not_a_url_is_refused() {
    let refused = run(
        words(&["--backend-url-env", "THE_URL", "--key-prefix", "p:"]),
        &env_of("THE_URL", Some("not a url".to_owned())),
    )
    .await
    .expect_err("a value that is no url is refused");
    assert!(matches!(
        refused,
        UnlinkCommandError::Unlink(UnlinkError::Url(_))
    ));
    assert!(
        refused
            .to_string()
            .starts_with("the Backend url is not one: "),
        "{refused}"
    );
}

#[tokio::test]
async fn an_empty_prefix_is_refused_with_the_unlinks_own_words() {
    let refused = run(
        words(&["--backend-url-env", "THE_URL", "--key-prefix", ""]),
        &env_of("THE_URL", Some("redis://127.0.0.1:1".to_owned())),
    )
    .await
    .expect_err("an empty prefix is refused");
    assert_eq!(
        refused.to_string(),
        "an empty key prefix would unlink every key of the Backend: refused"
    );
}

#[tokio::test]
async fn the_line_printed_counts_what_was_unlinked() {
    let redis = Redis::start().await.expect("a Redis starts");
    let client = redis::Client::open(redis.url()).expect("a url");
    let mut connection = client
        .get_multiplexed_async_connection()
        .await
        .expect("connects");
    for key in ["a:1", "a:2", "b:1"] {
        let _: () = redis::cmd("SET")
            .arg(key)
            .arg("v")
            .query_async(&mut connection)
            .await
            .expect("a key is set");
    }
    let line = run(
        words(&["--backend-url-env", "THE_URL", "--key-prefix", "a:"]),
        &env_of("THE_URL", Some(redis.url().to_owned())),
    )
    .await
    .expect("the unlink succeeds");
    assert_eq!(line, "unlinked 2 keys under `a:`");
    assert_eq!(redis.keys("*").await.expect("listed"), ["b:1"]);
}
