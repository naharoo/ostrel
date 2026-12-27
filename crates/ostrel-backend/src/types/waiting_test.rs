use super::*;
use crate::types::MAX_BACKEND_TIME_MICROS;

fn at(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn entry(until: i64, recheck_at: Option<i64>) -> WaitEntry {
    WaitEntry {
        call: CallId::generate(),
        until: at(until),
        recheck_at: recheck_at.map(at),
    }
}

fn refusal(entries: &[WaitEntry]) -> String {
    match check_wait_batch(entries) {
        Err(BackendError::Invalid { detail }) => detail,
        other => panic!("expected an invalid batch, got {other:?}"),
    }
}

#[test]
fn an_entry_is_due_at_its_recheck_or_at_the_end_of_its_wait() {
    assert_eq!(entry(900, None).due(), at(900));
    assert_eq!(entry(900, Some(400)).due(), at(400));
}

#[test]
fn a_batch_of_one_entry_and_a_batch_of_the_bound_are_taken() {
    assert!(check_wait_batch(&[entry(900, None)]).is_ok());
    let at_the_bound: Vec<WaitEntry> = (0..WAIT_BATCH_BOUND).map(|_| entry(900, None)).collect();
    assert!(check_wait_batch(&at_the_bound).is_ok());
}

#[test]
fn an_empty_batch_is_refused() {
    assert_eq!(refusal(&[]), "a batch of waits holds no entry");
}

#[test]
fn a_batch_above_the_bound_is_refused_saying_its_size() {
    let above: Vec<WaitEntry> = (0..=WAIT_BATCH_BOUND).map(|_| entry(900, None)).collect();
    assert_eq!(
        refusal(&above),
        format!(
            "a batch of {} waits is above the bound of {WAIT_BATCH_BOUND}",
            WAIT_BATCH_BOUND + 1
        )
    );
}

#[test]
fn an_end_beyond_the_time_range_is_refused_naming_its_call_and_the_end_at_the_range_is_taken() {
    assert!(check_wait_batch(&[entry(MAX_BACKEND_TIME_MICROS, None)]).is_ok());
    let beyond = entry(MAX_BACKEND_TIME_MICROS + 1, None);
    assert_eq!(
        refusal(&[entry(900, None), beyond.clone()]),
        format!(
            "the end {} of the wait of call {} is beyond the backend time range",
            beyond.until, beyond.call
        )
    );
}

#[test]
fn a_recheck_after_the_end_is_refused_naming_its_call_and_one_at_the_end_is_taken() {
    assert!(check_wait_batch(&[entry(900, Some(900))]).is_ok());
    let late = entry(900, Some(901));
    assert_eq!(
        refusal(std::slice::from_ref(&late)),
        format!(
            "the re-check {} of call {} is after the end of its wait {}",
            at(901),
            late.call,
            at(900)
        )
    );
}
