//! The arguments of the `asleep` command of the Rust driver: which are legal, and what an illegal one is refused with.

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const DRIVER: &str = env!("CARGO_BIN_EXE_ostrel-sdk-conformance-rust-driver");
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

struct Driver {
    process: Child,
    input: ChildStdin,
    output: tokio::io::Lines<BufReader<ChildStdout>>,
}

impl Driver {
    #[expect(
        clippy::expect_used,
        reason = "a helper of the tests below: a driver that does not start fails them"
    )]
    async fn started() -> Self {
        let mut process = Command::new(DRIVER)
            .env("OSTREL_ENDPOINT", "http://127.0.0.1:1")
            .env("OSTREL_TOKEN_ENDPOINT", "http://127.0.0.1:1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the driver starts");
        let input = process.stdin.take().expect("a piped stdin");
        let output = BufReader::new(process.stdout.take().expect("a piped stdout")).lines();
        let mut driver = Self {
            process,
            input,
            output,
        };
        let ready = driver.line().await;
        assert_eq!(ready.get("ready"), Some(&json!(true)));
        driver
    }

    #[expect(
        clippy::expect_used,
        reason = "a helper of the tests below: a driver that stays silent fails them"
    )]
    async fn line(&mut self) -> Value {
        let line = tokio::time::timeout(ANSWER_WITHIN, self.output.next_line())
            .await
            .expect("the driver answers within the bound")
            .expect("the driver's output reads")
            .expect("the driver has not ended");
        serde_json::from_str(&line).expect("a line of JSON")
    }

    #[expect(
        clippy::expect_used,
        reason = "a helper of the tests below: a command that cannot be written fails them"
    )]
    async fn asks(&mut self, command: Value) -> Value {
        let mut text = command.to_string();
        text.push('\n');
        self.input
            .write_all(text.as_bytes())
            .await
            .expect("the command is written");
        self.line().await
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        drop(self.process.start_kill());
    }
}

async fn answer_to(arguments: Value) -> Value {
    let mut driver = Driver::started().await;
    let mut command = json!({"id": "1", "cmd": "asleep", "wait": "sdk-keepalive-silence"});
    if let (Some(command), Some(arguments)) = (command.as_object_mut(), arguments.as_object()) {
        command.extend(arguments.clone());
    }
    driver.asks(command).await
}

#[tokio::test]
async fn began_of_zero_is_refused() {
    let answer = answer_to(json!({"began": 0})).await;
    assert_eq!(
        answer.get("err"),
        Some(&json!({"kind": "argument", "message": "`began` is a positive whole number"}))
    );
}

#[tokio::test]
async fn began_that_is_no_number_is_refused() {
    let answer = answer_to(json!({"began": "two"})).await;
    assert_eq!(
        answer.get("err"),
        Some(&json!({"kind": "argument", "message": "`began` is a positive whole number"}))
    );
}

#[tokio::test]
async fn count_and_began_together_are_refused() {
    let answer = answer_to(json!({"count": 1, "began": 2})).await;
    assert_eq!(
        answer.get("err"),
        Some(&json!({"kind": "argument", "message": "`count` and `began` are alternatives"}))
    );
}
