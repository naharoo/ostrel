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
    let mut out = Vec::new();
    let mut err = Vec::new();

    let exit = refuse(&mut out, &mut err, &"the backend is unreachable");

    assert_eq!(exit, Exit::Failed);
    assert_eq!(out, b"");
    assert_eq!(err, b"the backend is unreachable\n");
}

#[test]
fn a_refusal_that_cannot_be_written_still_fails_the_command() {
    struct Closed;

    impl std::io::Write for Closed {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the stream is closed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("the stream is closed"))
        }
    }

    assert_eq!(
        refuse(&mut Vec::new(), &mut Closed, &"nobody reads this"),
        Exit::Failed
    );
}
