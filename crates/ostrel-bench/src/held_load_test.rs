use super::{HeldLoad, held_load, held_load_line};

#[test]
fn an_unset_variable_asks_for_no_load() {
    assert_eq!(held_load(None), Ok(None));
}

#[test]
fn calls_and_in_flight_are_read_from_the_two_numbers() {
    assert_eq!(
        held_load(Some("4000x64")),
        Ok(Some(HeldLoad {
            calls: 4000,
            in_flight: 64
        }))
    );
}

#[test]
fn a_value_that_is_not_two_positive_numbers_is_refused_with_what_was_asked() {
    for asked in ["4000", "0x64", "4000x0", "ax64", "4000xb", "4000x64x1"] {
        assert_eq!(
            held_load(Some(asked)),
            Err(format!(
                "OSTREL_BENCH_HELD_LOAD is `{asked}`, not `<calls>x<in flight>` of two positive numbers"
            )),
            "{asked}"
        );
    }
}

#[test]
fn the_line_tells_the_cost_per_call_split_into_user_and_system() {
    let load = HeldLoad {
        calls: 2000,
        in_flight: 64,
    };
    assert_eq!(
        held_load_line(8000, load, 1_600_000, 400_000),
        "node CPU per call over 2000 calls at 64 in flight with 8000 calls held: 1000 us (800 user + 200 system)"
    );
}
