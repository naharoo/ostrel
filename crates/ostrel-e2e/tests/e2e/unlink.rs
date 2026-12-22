//! `ostrel-bench unlink` as the reset script of the bench environment runs it: the real binary, the Backend's url
//! in the environment variable it names, against a Redis that holds keys of the prefix, of another prefix and of
//! none.

use std::process::Output;
use std::time::Duration;

use ostrel_e2e::redis::Redis;
use tokio::process::Command;

use crate::remote_rig::harness_binary;
use crate::support::Test;

const RUN_BOUND: Duration = Duration::from_mins(5);
const URL_VARIABLE: &str = "BENCH_ADMIN_URL";

const NODES_PREFIX_KEYS: [&str; 3] = ["ostrel:call:1", "ostrel:call:2", "ostrel:registration:1"];
const HARNESS_PREFIX_KEYS: [&str; 2] = ["bench-claim-1:call:1", "bench-herd-2:queue"];
const OTHER_PREFIX_KEYS: [&str; 2] = ["ostrelx:call:1", "other:call:1"];
const KEYS_OF_NO_PREFIX: [&str; 2] = ["plain", "bench"];

async fn seeded() -> Result<Redis, Box<dyn std::error::Error>> {
    let redis = Redis::start().await?;
    for key in NODES_PREFIX_KEYS
        .iter()
        .chain(&HARNESS_PREFIX_KEYS)
        .chain(&OTHER_PREFIX_KEYS)
        .chain(&KEYS_OF_NO_PREFIX)
    {
        redis.set_key(key).await?;
    }
    Ok(redis)
}

fn sorted(keys: impl IntoIterator<Item = &'static str>) -> Vec<String> {
    let mut keys: Vec<String> = keys.into_iter().map(str::to_owned).collect();
    keys.sort();
    keys
}

async fn unlink(url: Option<&str>, args: &[&str]) -> Result<Output, Box<dyn std::error::Error>> {
    let harness = harness_binary().await?;
    let mut command = Command::new(harness);
    command
        .arg("unlink")
        .args(args)
        .env_remove(URL_VARIABLE)
        .kill_on_drop(true);
    if let Some(url) = url {
        command.env(URL_VARIABLE, url);
    }
    Ok(tokio::time::timeout(RUN_BOUND, command.output())
        .await
        .map_err(|_elapsed| format!("unlink took longer than {RUN_BOUND:?}"))??)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[tokio::test]
async fn unlink_removes_the_keys_under_the_prefix_prints_how_many_and_leaves_every_other_key()
-> Test {
    let redis = seeded().await?;

    let nodes = unlink(
        Some(redis.url()),
        &["--backend-url-env", URL_VARIABLE, "--key-prefix", "ostrel:"],
    )
    .await?;
    assert!(nodes.status.success(), "{}", text(&nodes.stderr));
    assert_eq!(text(&nodes.stdout), "unlinked 3 keys under `ostrel:`\n");
    assert_eq!(text(&nodes.stderr), "");
    assert_eq!(
        redis.keys("*").await?,
        sorted(
            HARNESS_PREFIX_KEYS
                .into_iter()
                .chain(OTHER_PREFIX_KEYS)
                .chain(KEYS_OF_NO_PREFIX)
        )
    );

    let harness = unlink(
        Some(redis.url()),
        &["--backend-url-env", URL_VARIABLE, "--key-prefix", "bench-"],
    )
    .await?;
    assert!(harness.status.success(), "{}", text(&harness.stderr));
    assert_eq!(text(&harness.stdout), "unlinked 2 keys under `bench-`\n");
    assert_eq!(
        redis.keys("*").await?,
        sorted(OTHER_PREFIX_KEYS.into_iter().chain(KEYS_OF_NO_PREFIX))
    );

    let again = unlink(
        Some(redis.url()),
        &["--backend-url-env", URL_VARIABLE, "--key-prefix", "ostrel:"],
    )
    .await?;
    assert!(again.status.success(), "{}", text(&again.stderr));
    assert_eq!(text(&again.stdout), "unlinked 0 keys under `ostrel:`\n");
    Ok(())
}

#[tokio::test]
async fn unlink_refuses_what_it_must_with_a_non_zero_status_the_exact_words_and_every_key_kept()
-> Test {
    let redis = seeded().await?;
    let everything = redis.keys("*").await?;
    let refusals: [(Option<&str>, &[&str], &str); 8] = [
        (
            Some(redis.url()),
            &["--backend-url-env", URL_VARIABLE, "--key-prefix", ""],
            "bench failed: an empty key prefix would unlink every key of the Backend: refused\n",
        ),
        (
            Some(redis.url()),
            &["--backend-url-env", URL_VARIABLE, "--key-prefix", "ostrel"],
            "bench failed: the key prefix `ostrel` does not end in `:` or `-`: it would also unlink the keys of every prefix that begins with it\n",
        ),
        (
            None,
            &["--backend-url-env", URL_VARIABLE, "--key-prefix", "ostrel:"],
            "bench failed: the variable `BENCH_ADMIN_URL` holds no Backend url: it is unset or empty\n",
        ),
        (
            Some(""),
            &["--backend-url-env", URL_VARIABLE, "--key-prefix", "ostrel:"],
            "bench failed: the variable `BENCH_ADMIN_URL` holds no Backend url: it is unset or empty\n",
        ),
        (
            Some(redis.url()),
            &[
                "--backend-url-env",
                URL_VARIABLE,
                "--backend-url-env",
                URL_VARIABLE,
                "--key-prefix",
                "ostrel:",
            ],
            "bench failed: `--backend-url-env` is given twice\n",
        ),
        (
            Some(redis.url()),
            &["--backend-url-env", URL_VARIABLE, "--key-prefix"],
            "bench failed: `--key-prefix` needs a value\n",
        ),
        (
            Some(redis.url()),
            &["--backend-url-env", URL_VARIABLE],
            "bench failed: `--key-prefix` is not given\n",
        ),
        (
            Some(redis.url()),
            &["--key-prefix", "ostrel:", "--force", "1"],
            "bench failed: `--force` is not an argument of unlink\n",
        ),
    ];
    for (url, args, message) in refusals {
        let ran = unlink(url, &args).await?;
        assert!(!ran.status.success(), "{args:?} was not refused");
        assert_eq!(text(&ran.stdout), "", "{args:?}");
        assert_eq!(text(&ran.stderr), message, "{args:?}");
        assert_eq!(redis.keys("*").await?, everything, "{args:?}");
    }

    let not_a_url = unlink(
        Some("not a url"),
        &["--backend-url-env", URL_VARIABLE, "--key-prefix", "ostrel:"],
    )
    .await?;
    assert!(!not_a_url.status.success());
    assert_eq!(text(&not_a_url.stdout), "");
    assert!(
        text(&not_a_url.stderr).starts_with("bench failed: the Backend url is not one: "),
        "{}",
        text(&not_a_url.stderr)
    );
    assert_eq!(redis.keys("*").await?, everything);

    let nothing_listens = unlink(
        Some("redis://127.0.0.1:1"),
        &["--backend-url-env", URL_VARIABLE, "--key-prefix", "ostrel:"],
    )
    .await?;
    assert!(!nothing_listens.status.success());
    assert_eq!(text(&nothing_listens.stdout), "");
    assert!(
        text(&nothing_listens.stderr).starts_with("bench failed: the Backend failed the unlink: "),
        "{}",
        text(&nothing_listens.stderr)
    );
    Ok(())
}
