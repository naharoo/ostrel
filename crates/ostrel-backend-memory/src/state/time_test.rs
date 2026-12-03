use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

#[test]
fn the_first_observation_is_the_clock_time() {
    let mut time = TimeState::default();

    assert_eq!(time.observe(ts(7)), ts(7));
}

#[test]
fn a_later_clock_time_is_backend_time() {
    let mut time = TimeState::default();
    time.observe(ts(7));

    assert_eq!(time.observe(ts(9)), ts(9));
}

#[test]
fn the_same_clock_time_is_backend_time() {
    let mut time = TimeState::default();
    time.observe(ts(7));

    assert_eq!(time.observe(ts(7)), ts(7));
}

#[test]
fn an_earlier_clock_time_keeps_the_latest_backend_time() {
    let mut time = TimeState::default();
    time.observe(ts(7));

    assert_eq!(time.observe(ts(3)), ts(7));
}

#[test]
fn backend_time_moves_on_once_the_clock_passes_it_again() {
    let mut time = TimeState::default();
    time.observe(ts(7));
    time.observe(ts(3));

    assert_eq!(time.observe(ts(8)), ts(8));
}
