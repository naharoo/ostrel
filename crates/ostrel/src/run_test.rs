use super::*;

#[test]
fn a_command_that_succeeded_leaves_the_process_with_zero() {
    assert_eq!(Exit::Ok.code(), 0);
}

#[test]
fn a_command_that_failed_leaves_the_process_with_one() {
    assert_eq!(Exit::Failed.code(), 1);
}

#[test]
fn a_refusal_is_the_only_thing_a_failing_command_writes() {
    let mut err = Vec::new();

    let exit = refuse(&mut err, &"the backend is unreachable");

    assert_eq!(exit, Exit::Failed);
    assert_eq!(err, b"the backend is unreachable\n");
}

#[test]
fn a_refusal_that_cannot_be_written_still_fails_the_command() {
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the stream is closed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("the stream is closed"))
        }
    }

    assert_eq!(refuse(&mut Closed, &"nobody reads this"), Exit::Failed);
}

fn io_over<'a>(
    out: &'a mut Vec<u8>,
    err: &'a mut Vec<u8>,
    input: &'a mut &[u8],
    secrets: ostrel_config::SecretSource<'a>,
) -> Io<'a> {
    Io {
        out,
        err,
        input,
        secrets,
    }
}

fn no_secrets() -> ostrel_config::SecretSource<'static> {
    ostrel_config::SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    }
}

#[test]
fn the_warnings_of_a_contract_go_to_the_error_stream_and_its_summary_to_the_output_stream() {
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let mut io = io_over(&mut out, &mut err, &mut input, no_secrets());

    let exit = contract_answered(
        &mut io,
        Ok::<_, ContractRefused>(ContractAnswer {
            line: "sha256:abc: first revision".to_owned(),
            warnings: vec!["warning: a: B: c".to_owned(), "warning: d: E: f".to_owned()],
        }),
    );

    assert_eq!(exit, Exit::Ok);
    assert_eq!(out, b"sha256:abc: first revision\n");
    assert_eq!(err, b"warning: a: B: c\nwarning: d: E: f\n");
}

#[test]
fn a_contract_without_warnings_writes_nothing_to_the_error_stream() {
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let mut io = io_over(&mut out, &mut err, &mut input, no_secrets());

    let exit = contract_answered(
        &mut io,
        Ok::<_, ContractRefused>(ContractAnswer {
            line: "sha256:abc: no change".to_owned(),
            warnings: vec![],
        }),
    );

    assert_eq!(exit, Exit::Ok);
    assert_eq!(out, b"sha256:abc: no change\n");
    assert_eq!(err, b"");
}

#[test]
fn a_refused_contract_writes_its_refusal_to_the_error_stream_alone() {
    let (mut out, mut err, mut input) = (Vec::new(), Vec::new(), &b""[..]);
    let mut io = io_over(&mut out, &mut err, &mut input, no_secrets());

    let exit = contract_answered(
        &mut io,
        Err::<ContractAnswer, _>(ContractRefused::NoToken { var: "T" }),
    );

    assert_eq!(exit, Exit::Failed);
    assert_eq!(out, b"");
    assert_eq!(
        err,
        b"a contract push needs a bearer token in the `T` environment variable\n"
    );
}
