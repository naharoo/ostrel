use super::*;

const EXPECTED: Expectation<'static> = Expectation {
    sdk: "ostrel-rust",
    run: "RUN_7A1F",
};

fn lines(of: &[&str]) -> Vec<String> {
    of.iter().map(|line| (*line).to_owned()).collect()
}

fn answered() -> Observed {
    Observed {
        caller_printed: lines(&[
            "reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F",
        ]),
        caller_succeeded: true,
        responder_handled: lines(&["handled Grüße ✓ 你好"]),
    }
}

#[test]
fn the_request_is_the_one_whose_answer_the_responder_cannot_guess_without_decoding_it() {
    let request = request_arguments();
    assert_eq!(
        request,
        lines(&[
            "--text",
            "Grüße ✓ 你好",
            "--numbers",
            "3,-1,40",
            "--blob-hex",
            "00ff10807f"
        ])
    );
}

#[test]
fn a_caller_that_printed_the_reply_the_request_decides_and_a_responder_that_handled_it_once_is_judged_answered()
 {
    assert_eq!(judge(&answered(), &EXPECTED), Ok(()));
}

#[test]
fn a_consumer_that_imports_its_packages_and_calls_nothing_is_refused_naming_the_missing_call() {
    let silent = Observed {
        caller_printed: lines(&[]),
        caller_succeeded: true,
        responder_handled: lines(&[]),
    };
    let refusal = judge(&silent, &EXPECTED).expect_err("nothing was called");
    assert_eq!(
        refusal.to_string(),
        "the consumer made no call: its caller printed no `reply` line and its responder handled nothing"
    );
}

#[test]
fn a_reply_the_request_does_not_decide_is_refused_with_both_texts() {
    let mut wrong = answered();
    wrong.caller_printed =
        lines(&["reply reversed=Grüße sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F"]);
    let refusal = judge(&wrong, &EXPECTED).expect_err("the text was not reversed");
    assert_eq!(
        refusal.to_string(),
        "the reply is not the one the request decides: expected `reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F`, got `reply reversed=Grüße sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F`"
    );
}

#[test]
fn a_reply_that_names_no_sdk_is_refused() {
    let mut wrong = answered();
    wrong.caller_printed =
        lines(&["reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by= run=RUN_7A1F"]);
    let refusal = judge(&wrong, &EXPECTED).expect_err("no SDK answered");
    assert_eq!(
        refusal.to_string(),
        "the reply is not the one the request decides: expected `reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F`, got `reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by= run=RUN_7A1F`"
    );
}

#[test]
fn a_reply_of_another_sdk_than_the_one_under_test_is_refused() {
    let mut other = answered();
    other.caller_printed = lines(&[
        "reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-python run=RUN_7A1F",
    ]);
    let refusal = judge(&other, &EXPECTED).expect_err("another SDK answered");
    assert_eq!(
        refusal.to_string(),
        "the reply is not the one the request decides: expected `reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F`, got `reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-python run=RUN_7A1F`"
    );
}

#[test]
fn a_reply_whose_stub_names_another_run_than_this_one_is_refused() {
    let mut other = answered();
    other.caller_printed =
        lines(&["reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_UNSET"]);
    let refusal = judge(&other, &EXPECTED).expect_err("the stub was generated for another run");
    assert_eq!(
        refusal.to_string(),
        "the reply is not the one the request decides: expected `reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F`, got `reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_UNSET`"
    );
}

#[test]
fn a_caller_that_failed_is_refused_with_what_it_printed() {
    let mut failed = answered();
    failed.caller_succeeded = false;
    let refusal = judge(&failed, &EXPECTED).expect_err("the caller exited with a failure");
    assert_eq!(
        refusal.to_string(),
        "the caller failed after printing: reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-rust run=RUN_7A1F"
    );
}

#[test]
fn a_reply_the_responder_never_handled_is_refused_as_not_having_come_from_it() {
    let mut elsewhere = answered();
    elsewhere.responder_handled = lines(&[]);
    let refusal = judge(&elsewhere, &EXPECTED).expect_err("the responder handled nothing");
    assert_eq!(
        refusal.to_string(),
        "the responder handled 0 calls, not exactly one: []"
    );
}

#[test]
fn a_call_the_responder_handled_twice_is_refused() {
    let mut twice = answered();
    twice.responder_handled = lines(&["handled Grüße ✓ 你好", "handled Grüße ✓ 你好"]);
    let refusal = judge(&twice, &EXPECTED).expect_err("the responder handled it twice");
    assert_eq!(
        refusal.to_string(),
        "the responder handled 2 calls, not exactly one: [\"handled Grüße ✓ 你好\", \"handled Grüße ✓ 你好\"]"
    );
}

#[test]
fn a_responder_that_handled_another_text_is_refused() {
    let mut other = answered();
    other.responder_handled = lines(&["handled something else"]);
    let refusal = judge(&other, &EXPECTED).expect_err("the responder handled another text");
    assert_eq!(
        refusal.to_string(),
        "the responder handled 1 calls, not exactly one: [\"handled something else\"]"
    );
}

#[test]
fn the_node_comes_from_the_binary_first_then_the_image_then_the_released_image_of_the_version() {
    let source = |bin: Option<&str>, image: Option<&str>| NodeSource::of(bin, image, "0.1.0");
    assert_eq!(
        source(Some("/b"), Some("i")),
        NodeSource::Binary("/b".into())
    );
    assert_eq!(
        source(None, Some("i:1")),
        NodeSource::Image("i:1".to_owned())
    );
    assert_eq!(
        source(None, None),
        NodeSource::Image("ghcr.io/naharoo/ostrel:0.1.0".to_owned())
    );
    assert_eq!(source(Some(""), Some("")), source(None, None));
}

#[test]
fn an_image_reference_splits_at_its_tag_and_not_at_the_port_of_its_registry() {
    assert_eq!(name_and_tag("ostrel:0.1.0"), ("ostrel", "0.1.0"));
    assert_eq!(
        name_and_tag("ghcr.io/naharoo/ostrel:0.1.0"),
        ("ghcr.io/naharoo/ostrel", "0.1.0")
    );
    assert_eq!(
        name_and_tag("localhost:5000/ostrel"),
        ("localhost:5000/ostrel", "latest")
    );
    assert_eq!(name_and_tag("ostrel"), ("ostrel", "latest"));
}

#[test]
fn the_image_proves_its_release_by_what_its_entrypoint_prints_for_its_version() {
    assert_eq!(version_banner("0.1.0"), "ostrel 0.1.0");
}

#[tokio::test]
async fn a_binary_the_repository_built_is_refused_as_the_generator_of_stubs() {
    let refusal = NodeSource::Binary("/target/debug/ostrel".into())
        .released_binary_in(Path::new("/unused"), "0.1.0")
        .await
        .expect_err("a binary named by path is not the released artefact");
    assert_eq!(
        refusal.to_string(),
        "the binary /target/debug/ostrel is not the released artefact: a stub generator is taken from an image, never from a binary the repository built"
    );
}

fn words(of: &[&str]) -> Vec<String> {
    lines(of)
}

#[test]
fn three_words_are_an_exchange_of_a_consumer_an_sdk_and_a_run() {
    assert_eq!(
        Command::parse(&words(&["/work/consumer", "ostrel-python", "RUN_7A1F"])),
        Ok(Command::Exchange {
            consumer: PathBuf::from("/work/consumer"),
            sdk: "ostrel-python".to_owned(),
            run: "RUN_7A1F".to_owned(),
        })
    );
}

#[test]
fn generator_and_a_directory_ask_for_the_binary_that_generates_stubs() {
    assert_eq!(
        Command::parse(&words(&["generator", "/work/bin"])),
        Ok(Command::Generator {
            directory: PathBuf::from("/work/bin"),
        })
    );
}

#[test]
fn any_other_number_of_words_is_a_usage_error_naming_both_forms() {
    let expected = Err(Usage);
    assert_eq!(Command::parse(&words(&[])), expected);
    assert_eq!(Command::parse(&words(&["generator"])), expected);
    assert_eq!(Command::parse(&words(&["generator", "/a", "/b"])), expected);
    assert_eq!(
        Command::parse(&words(&["/work/consumer", "ostrel-python"])),
        expected
    );
    assert_eq!(
        Usage.to_string(),
        "usage: ostrel-e2e-consumer-exchange <consumer> <sdk> <run> | ostrel-e2e-consumer-exchange generator <directory>"
    );
}
