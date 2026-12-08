use ostrel_sdk::{DeclaredReply, Handled};
use ostrel_testkit::shipping_contract::pb as shipping;

use super::*;

#[test]
fn every_behaviour_reads_back_from_the_order_id_that_scripts_it() {
    for behaviour in [
        Behaviour::Answer,
        Behaviour::Sleep(Duration::from_millis(1_500)),
        Behaviour::Hang,
        Behaviour::AfterCancelled("after".to_owned()),
        Behaviour::Gate("first".to_owned()),
        Behaviour::AfterCancelledOnFirstAttempt("held".to_owned()),
        Behaviour::Panic("secret-marker".to_owned()),
        Behaviour::PanicOnFirstAttempt("first-marker".to_owned()),
        Behaviour::PanicAfterGate {
            gate: "held".to_owned(),
            marker: "late-marker".to_owned(),
        },
        Behaviour::ReportsProgress {
            report: "report".to_owned(),
            finish: "finish".to_owned(),
        },
        Behaviour::ReportsTwice {
            first: "first".to_owned(),
            second: "second".to_owned(),
            finish: "finish".to_owned(),
        },
        Behaviour::DeclaredError,
        Behaviour::UndeclaredError,
        Behaviour::UndecodableReply,
        Behaviour::Fail,
        Behaviour::RetryableOnFirstAttempt,
        Behaviour::Refuse,
        Behaviour::ReturnCancelled,
        Behaviour::ReadContext,
        Behaviour::CancelsUnasked,
    ] {
        assert_eq!(Behaviour::of(&behaviour.order_id("o-1")), behaviour);
    }
}

#[test]
fn a_handler_that_returns_its_cancellation_waits_for_the_cancel_on_every_attempt() {
    let behaviour = Behaviour::ReturnCancelled;

    assert!(behaviour.waits_for_cancel_on_attempt(1));
    assert!(behaviour.waits_for_cancel_on_attempt(2));
}

#[test]
fn the_handlers_that_say_something_with_their_error_wait_for_nothing_and_panic_on_no_attempt() {
    for behaviour in [
        Behaviour::RetryableOnFirstAttempt,
        Behaviour::Refuse,
        Behaviour::ReadContext,
        Behaviour::CancelsUnasked,
        Behaviour::ReportsTwice {
            first: "first".to_owned(),
            second: "second".to_owned(),
            finish: "finish".to_owned(),
        },
    ] {
        assert!(!behaviour.waits_for_cancel_on_attempt(1), "{behaviour:?}");
        assert!(!behaviour.panics_on_attempt(1), "{behaviour:?}");
    }
}

#[test]
fn an_order_id_that_scripts_nothing_is_answered_at_once() {
    assert_eq!(Behaviour::of("o-1"), Behaviour::Answer);
}

#[test]
fn a_sleep_with_no_number_of_milliseconds_is_answered_at_once() {
    assert_eq!(Behaviour::of("sleep:soon:o-1"), Behaviour::Answer);
}

#[test]
fn the_tag_of_an_order_id_is_kept_whole() {
    assert_eq!(
        Behaviour::Gate("g".to_owned()).order_id("a:b"),
        "gate:g:a:b"
    );
}

#[test]
fn a_parcel_that_scripts_nothing_is_answered_with_its_label() {
    assert_eq!(
        shipping_reply("p-1"),
        Handled::Response(
            shipping::Label {
                number: label_number("p-1")
            }
            .encode_to_vec()
        )
    );
}

#[test]
fn a_parcel_that_scripts_the_declared_error_is_answered_with_it() {
    let parcel = Behaviour::DeclaredError.order_id("p-1");

    assert_eq!(
        shipping_reply(&parcel),
        Handled::Declared(DeclaredReply::new(
            "acme.shipping.v1.CarrierUnavailable",
            shipping::CarrierUnavailable {
                carrier: CARRIER.to_owned()
            }
            .encode_to_vec()
        ))
    );
}

#[test]
fn a_parcel_that_scripts_an_undeclared_error_is_answered_with_a_type_the_op_does_not_declare() {
    let parcel = Behaviour::UndeclaredError.order_id("p-1");

    let Handled::Declared(reply) = shipping_reply(&parcel) else {
        panic!("the reply was not an error");
    };

    assert_eq!(reply.type_name(), "acme.shipping.v1.Label");
}

#[test]
fn a_parcel_that_scripts_an_undecodable_reply_is_answered_with_bytes_that_are_no_label() {
    let parcel = Behaviour::UndecodableReply.order_id("p-1");

    let Handled::Response(bytes) = shipping_reply(&parcel) else {
        panic!("the reply was not a response");
    };

    assert!(shipping::Label::decode(bytes.as_slice()).is_err());
}

#[test]
fn a_parcel_that_scripts_a_failure_is_answered_with_an_error_the_handler_cannot_name() {
    let parcel = Behaviour::Fail.order_id("p-1");

    let Handled::Undeclared { description } = shipping_reply(&parcel) else {
        panic!("the reply was not an undeclared error");
    };

    assert!(description.contains(&parcel), "{description}");
}

#[test]
fn the_label_of_a_parcel_names_it() {
    assert_eq!(label_number("p-1"), "LBL-p-1");
}

#[test]
fn a_handler_scripted_to_panic_on_its_first_attempt_panics_on_that_attempt_only() {
    let behaviour = Behaviour::PanicOnFirstAttempt("m".to_owned());

    assert_eq!(
        [1, 2, 3].map(|attempt| behaviour.panics_on_attempt(attempt)),
        [true, false, false]
    );
}

#[test]
fn a_handler_scripted_to_panic_panics_on_every_attempt() {
    let behaviour = Behaviour::Panic("m".to_owned());

    assert_eq!(
        [1, 2, 3].map(|attempt| behaviour.panics_on_attempt(attempt)),
        [true, true, true]
    );
}

#[test]
fn a_handler_scripted_to_answer_panics_on_no_attempt() {
    assert!(!Behaviour::Answer.panics_on_attempt(1));
}

#[test]
fn the_marker_of_a_panic_on_the_first_attempt_is_kept_whole() {
    assert_eq!(
        Behaviour::of("panic-first:a:b:c"),
        Behaviour::PanicOnFirstAttempt("a".to_owned())
    );
}

#[test]
fn a_handler_scripted_to_wait_for_the_cancel_of_its_first_attempt_does_so_on_that_attempt_only() {
    let behaviour = Behaviour::AfterCancelledOnFirstAttempt("g".to_owned());

    assert_eq!(
        [1, 2, 3].map(|attempt| behaviour.waits_for_cancel_on_attempt(attempt)),
        [true, false, false]
    );
    assert!(!Behaviour::Answer.waits_for_cancel_on_attempt(1));
    assert!(Behaviour::AfterCancelled("g".to_owned()).waits_for_cancel_on_attempt(2));
}

#[test]
fn the_gate_of_a_wait_for_the_cancel_of_the_first_attempt_is_kept_whole() {
    assert_eq!(
        Behaviour::of("after-cancelled-first:a:b:c"),
        Behaviour::AfterCancelledOnFirstAttempt("a".to_owned())
    );
}

#[test]
fn an_id_that_scripts_groups_scripts_each_for_the_group_it_names() {
    let id = Behaviour::by_group(
        "t-1",
        &[
            ("north", &Behaviour::Hang),
            ("south", &Behaviour::Panic("boom".to_owned())),
        ],
    );

    assert_eq!(
        [
            Behaviour::of_group(&id, "north"),
            Behaviour::of_group(&id, "south"),
            Behaviour::of_group(&id, "east"),
        ],
        [
            Behaviour::Hang,
            Behaviour::Panic("boom".to_owned()),
            Behaviour::Answer
        ]
    );
}

#[test]
fn an_id_that_names_no_group_scripts_every_group_alike() {
    let id = Behaviour::Hang.order_id("t-1");

    assert_eq!(Behaviour::of_group(&id, "north"), Behaviour::Hang);
}

#[test]
fn a_handler_reports_the_same_message_for_every_call_but_names_its_group_in_a_broadcast_scripted_by_group()
 {
    let scripted = Behaviour::by_group("t", &[("east", &Behaviour::Answer)]);

    assert_eq!(reported_message("reports:a:b:t", "warehouse"), "half way");
    assert_eq!(reported_message(&scripted, "east"), "half way in east");
    assert_eq!(reported_message(&scripted, "north"), "half way in north");
}

#[test]
fn a_notice_of_zero_is_answered_at_once() {
    assert_eq!(Behaviour::of(&notice_order(0)), Behaviour::Answer);
}

#[test]
fn a_notice_of_a_number_waits_at_the_gate_that_number_names() {
    assert_eq!(notice_gate(7), "notice-7");
    assert_eq!(
        Behaviour::of(&notice_order(7)),
        Behaviour::Gate(notice_gate(7))
    );
}

#[test]
fn the_start_of_a_notice_is_told_from_the_start_of_another() {
    assert_ne!(notice_order(7), notice_order(8));
    assert_ne!(notice_order(0), notice_order(8));
}
