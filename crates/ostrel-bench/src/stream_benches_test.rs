use ostrel_bench::postgres::PostgresRig;

use crate::rig::Backend;

use super::entries_not_counted;

#[test]
fn a_stream_on_the_memory_backend_is_held_inside_the_node() {
    assert_eq!(
        entries_not_counted(Backend::Memory),
        "not counted (the memory Backend is inside the node)"
    );
}

#[test]
fn a_stream_on_postgres_is_held_as_rows_of_the_backend_which_this_rig_has_no_reader_for() {
    assert_eq!(
        entries_not_counted(Backend::Postgres(PostgresRig::default())),
        "not counted (the entries are rows in the Backend, and the rig has no reader for them)"
    );
}

#[test]
fn a_stream_on_redis_that_was_not_counted_says_only_that() {
    assert_eq!(entries_not_counted(Backend::Redis), "not counted");
}

#[test]
fn the_round_trips_of_a_row_are_split_over_channels_that_each_carry_at_least_one_trip_and_at_most_the_most_a_channel_takes() {
    let per_channel = super::trips_per_channel();

    assert_eq!(per_channel.iter().sum::<usize>(), super::BEHIND_SAMPLES);
    assert!(
        per_channel
            .iter()
            .all(|trips| (1..=super::MAX_TRIPS_PER_CHANNEL).contains(trips)),
        "{per_channel:?}"
    );
}
