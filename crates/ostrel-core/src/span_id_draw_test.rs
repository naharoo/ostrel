use std::sync::atomic::{AtomicU64, Ordering};

use ostrel_backend::types::SpanId;

use super::*;

fn id(number: u64) -> SpanId {
    SpanId::try_from(number.to_be_bytes()).unwrap()
}

#[test]
fn a_draw_is_the_number_the_source_answers_plus_one_so_that_it_is_never_zero() {
    for (answer, drawn) in [(0, 1), (41, 42), (u64::MAX - 1, u64::MAX)] {
        let draw = SpanIdDraw {
            below: &|_bound| answer,
        };

        assert_eq!(draw.draw(), id(drawn), "{answer}");
    }
}

#[test]
fn an_answer_at_or_above_the_bound_wraps_so_that_no_draw_leaves_the_ids() {
    let draw = SpanIdDraw {
        below: &|_bound| u64::MAX,
    };

    assert_eq!(draw.draw(), id(1));
}

#[test]
fn the_source_is_asked_for_a_number_below_the_largest_number_an_id_can_hold() {
    let asked = AtomicU64::new(0);
    let draw = SpanIdDraw {
        below: &|bound| {
            asked.store(bound.get(), Ordering::SeqCst);
            0
        },
    };

    draw.draw();

    assert_eq!(asked.load(Ordering::SeqCst), u64::MAX);
}

#[test]
fn many_draws_give_the_ids_in_the_order_they_were_drawn() {
    let next = AtomicU64::new(10);
    let draw = SpanIdDraw {
        below: &|_bound| next.fetch_add(1, Ordering::SeqCst),
    };

    assert_eq!(draw.draw_many(3), vec![id(11), id(12), id(13)]);
    assert_eq!(draw.draw_many(0), Vec::new());
    assert_eq!(draw.draw(), id(14));
}

#[test]
fn a_report_id_is_drawn_like_a_span_id_and_is_never_zero() {
    for (answer, drawn) in [(0, 1), (41, 42), (u64::MAX - 1, u64::MAX), (u64::MAX, 1)] {
        let draw = SpanIdDraw {
            below: &|_bound| answer,
        };

        assert_eq!(
            draw.draw_report_id(),
            ostrel_backend::types::ReportId::from_nonzero(
                std::num::NonZeroU64::new(drawn).unwrap()
            ),
            "{answer}"
        );
    }
}
