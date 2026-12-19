use std::collections::BTreeSet;

use ostrel_backend::types::QueueGroup;
use ostrel_gateway_proto::identifiers::{GroupName, OpId};

use super::*;

const CREATE: &str = "acme.orders.v1.Orders/Create";
const SHIP: &str = "acme.orders.v1.Orders/Ship";

fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

fn group(text: &str) -> GroupName {
    text.parse().unwrap()
}

fn rendered(series: &ClusterSeries) -> String {
    let mut exposition = String::new();
    series.render_into(&mut exposition).unwrap();
    exposition
}

/// The sample lines of the exposition, which is every line that is not a comment.
fn samples(series: &ClusterSeries) -> BTreeSet<String> {
    rendered(series)
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn lines(expected: &[&str]) -> BTreeSet<String> {
    expected.iter().map(|line| (*line).to_owned()).collect()
}

fn counts() -> ClusterCounts {
    ClusterCounts {
        calls_in_flight: [(op(CREATE), 3), (op(SHIP), 1)].into(),
        queue_depth: [
            ((op(CREATE), QueueGroup::Group(group("blue"))), 2),
            ((op(CREATE), QueueGroup::Group(group("green"))), 5),
            ((op(CREATE), QueueGroup::Unassigned), 1),
        ]
        .into(),
        registrations: [
            ((op(CREATE), group("blue")), 2),
            ((op(CREATE), group("green")), 1),
        ]
        .into(),
        free_credits: [
            ((op(CREATE), group("blue")), 7),
            ((op(CREATE), group("green")), 0),
        ]
        .into(),
    }
}

#[test]
fn nothing_is_exposed_before_anything_is_shown() {
    let series = ClusterSeries::new(true);

    assert_eq!(samples(&series), BTreeSet::new());
}

#[test]
fn counts_are_shown_by_op_and_group_with_no_node_label() {
    let series = ClusterSeries::new(true);

    series.show(&counts());

    assert_eq!(
        samples(&series),
        lines(&[
            "ostrel_calls_in_flight{op=\"acme.orders.v1.Orders/Create\"} 3",
            "ostrel_calls_in_flight{op=\"acme.orders.v1.Orders/Ship\"} 1",
            "ostrel_queue_depth{op=\"acme.orders.v1.Orders/Create\",group=\"blue\"} 2",
            "ostrel_queue_depth{op=\"acme.orders.v1.Orders/Create\",group=\"green\"} 5",
            "ostrel_queue_depth{op=\"acme.orders.v1.Orders/Create\",group=\"*\"} 1",
            "ostrel_registrations{op=\"acme.orders.v1.Orders/Create\",group=\"blue\"} 2",
            "ostrel_registrations{op=\"acme.orders.v1.Orders/Create\",group=\"green\"} 1",
            "ostrel_responder_free_credits{op=\"acme.orders.v1.Orders/Create\",group=\"blue\"} 7",
            "ostrel_responder_free_credits{op=\"acme.orders.v1.Orders/Create\",group=\"green\"} 0",
        ])
    );
}

#[test]
fn a_new_reading_takes_away_the_series_that_are_not_in_it_and_updates_the_rest() {
    let series = ClusterSeries::new(true);
    series.show(&counts());

    series.show(&ClusterCounts {
        calls_in_flight: [(op(CREATE), 4)].into(),
        queue_depth: [((op(CREATE), QueueGroup::Group(group("blue"))), 1)].into(),
        registrations: [((op(CREATE), group("green")), 1)].into(),
        free_credits: [((op(CREATE), group("green")), 3)].into(),
    });

    assert_eq!(
        samples(&series),
        lines(&[
            "ostrel_calls_in_flight{op=\"acme.orders.v1.Orders/Create\"} 4",
            "ostrel_queue_depth{op=\"acme.orders.v1.Orders/Create\",group=\"blue\"} 1",
            "ostrel_registrations{op=\"acme.orders.v1.Orders/Create\",group=\"green\"} 1",
            "ostrel_responder_free_credits{op=\"acme.orders.v1.Orders/Create\",group=\"green\"} 3",
        ]),
        "an op or group that is not in the reading is no longer exposed"
    );
}

#[test]
fn hiding_takes_away_every_series_and_a_later_reading_shows_them_again() {
    let series = ClusterSeries::new(true);
    series.show(&counts());

    series.hide();
    assert_eq!(samples(&series), BTreeSet::new());

    series.show(&counts());
    assert_eq!(samples(&series).len(), 9);
}

#[test]
fn where_the_group_label_is_off_the_groups_of_an_op_are_summed_and_no_series_names_one() {
    let series = ClusterSeries::new(false);

    series.show(&counts());

    assert_eq!(
        samples(&series),
        lines(&[
            "ostrel_calls_in_flight{op=\"acme.orders.v1.Orders/Create\"} 3",
            "ostrel_calls_in_flight{op=\"acme.orders.v1.Orders/Ship\"} 1",
            "ostrel_queue_depth{op=\"acme.orders.v1.Orders/Create\"} 8",
            "ostrel_registrations{op=\"acme.orders.v1.Orders/Create\"} 3",
            "ostrel_responder_free_credits{op=\"acme.orders.v1.Orders/Create\"} 7",
        ])
    );
}

#[test]
fn a_scrape_waits_for_the_reading_being_shown_and_sees_it_whole() {
    let series = ClusterSeries::new(true);
    series.show(&counts());
    let before = rendered(&series);
    let in_progress = series.shown.lock().unwrap();

    let scraped = std::thread::scope(|scope| {
        let scrape = scope.spawn(|| rendered(&series));
        for _ in 0..100_000 {
            if scrape.is_finished() {
                break;
            }
            std::thread::yield_now();
        }
        let finished_early = scrape.is_finished();
        drop(in_progress);
        (finished_early, scrape.join().unwrap())
    });

    assert_eq!(
        scraped,
        (false, before),
        "a scrape does not read between the steps of a reading, and sees the whole one once it ends"
    );
}
