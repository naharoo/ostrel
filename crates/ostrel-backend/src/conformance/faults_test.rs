use super::*;
use crate::types::{ExpiryId, ExpiryKind, SweepKind};

fn deliveries(faults: &Faults, calls: usize) -> Vec<Delivery> {
    (0..calls).map(|_| faults.take_delivery()).collect()
}

fn claim_fates(faults: &Faults, claims: usize) -> Vec<ClaimFate> {
    (0..claims).map(|_| faults.take_claim_fate()).collect()
}

#[test]
fn without_faults_every_call_is_delivered_once() {
    let faults = Faults::default();

    assert_eq!(deliveries(&faults, 3), vec![Delivery::Once; 3]);
}

#[test]
fn make_unavailable_fails_exactly_the_next_n_calls() {
    let faults = Faults::default();

    faults.make_unavailable(2);

    assert_eq!(
        deliveries(&faults, 3),
        vec![Delivery::Unavailable, Delivery::Unavailable, Delivery::Once]
    );
}

#[test]
fn make_unavailable_for_zero_calls_injects_nothing() {
    let faults = Faults::default();

    faults.make_unavailable(0);

    assert_eq!(faults.take_delivery(), Delivery::Once);
}

#[test]
fn make_unavailable_replaces_the_remaining_unavailability() {
    let faults = Faults::default();
    faults.make_unavailable(5);

    faults.make_unavailable(1);

    assert_eq!(
        deliveries(&faults, 2),
        vec![Delivery::Unavailable, Delivery::Once]
    );
}

#[test]
fn duplicate_delivers_exactly_the_next_n_calls_twice() {
    let faults = Faults::default();

    faults.duplicate(2);

    assert_eq!(
        deliveries(&faults, 3),
        vec![Delivery::Twice, Delivery::Twice, Delivery::Once]
    );
}

#[test]
fn duplicate_replaces_the_remaining_duplication() {
    let faults = Faults::default();
    faults.duplicate(5);

    faults.duplicate(0);

    assert_eq!(faults.take_delivery(), Delivery::Once);
}

#[test]
fn an_unavailable_call_is_not_duplicated_and_keeps_the_duplication_for_later() {
    let faults = Faults::default();
    faults.make_unavailable(1);
    faults.duplicate(1);

    assert_eq!(
        deliveries(&faults, 3),
        vec![Delivery::Unavailable, Delivery::Twice, Delivery::Once]
    );
}

#[test]
fn without_faults_every_claim_is_kept() {
    let faults = Faults::default();

    assert_eq!(claim_fates(&faults, 2), vec![ClaimFate::Kept; 2]);
}

#[test]
fn drop_claims_drops_exactly_the_next_n_claims() {
    let faults = Faults::default();

    faults.drop_claims(2);

    assert_eq!(
        claim_fates(&faults, 3),
        vec![ClaimFate::Dropped, ClaimFate::Dropped, ClaimFate::Kept]
    );
}

#[test]
fn drop_claims_replaces_the_remaining_dropped_claims() {
    let faults = Faults::default();
    faults.drop_claims(5);

    faults.drop_claims(0);

    assert_eq!(faults.take_claim_fate(), ClaimFate::Kept);
}

#[test]
fn deliveries_do_not_use_up_dropped_claims() {
    let faults = Faults::default();
    faults.drop_claims(1);

    faults.take_delivery();

    assert_eq!(faults.take_claim_fate(), ClaimFate::Dropped);
}

#[test]
fn notifications_are_delivered_by_default() {
    let faults = Faults::default();

    assert_eq!(
        faults.notification_delivery(),
        NotificationDelivery::Delivered
    );
}

#[test]
fn drop_notifications_drops_them_until_delivered_again() {
    let faults = Faults::default();

    faults.drop_notifications();
    let while_dropped = faults.notification_delivery();
    faults.deliver_notifications();

    assert_eq!(while_dropped, NotificationDelivery::Dropped);
    assert_eq!(
        faults.notification_delivery(),
        NotificationDelivery::Delivered
    );
}

#[test]
fn notification_delivery_is_independent_of_the_call_budgets() {
    let faults = Faults::default();
    faults.drop_notifications();

    assert_eq!(faults.take_delivery(), Delivery::Once);
    assert_eq!(faults.take_claim_fate(), ClaimFate::Kept);
}

#[test]
fn an_injected_unavailability_says_it_was_injected() {
    assert_eq!(
        InjectedFault::Unavailable.to_string(),
        "the backend is unavailable (injected fault)"
    );
}

#[test]
fn a_pass_block_is_found_for_the_pass_it_was_set_on_and_no_other() {
    let faults = Faults::default();

    let block = faults.block_pass_of(PassOf::Reaper(ExpiryKind::Queue));

    assert!(
        faults
            .blocking(PassOf::Reaper(ExpiryKind::Queue))
            .is_some_and(|found| Arc::ptr_eq(&found, &block))
    );
    assert!(
        faults
            .blocking(PassOf::Reaper(ExpiryKind::Dispatch))
            .is_none()
    );
    assert!(faults.blocking(PassOf::Sweeper(SweepKind::Calls)).is_none());
}

#[test]
fn a_block_on_a_sweeper_is_not_a_block_on_the_reaper_of_the_same_name() {
    let faults = Faults::default();
    let _block = faults.block_pass_of(PassOf::Sweeper(SweepKind::Calls));

    assert!(
        faults
            .blocking(PassOf::Reaper(ExpiryKind::CallDeadline))
            .is_none()
    );
    assert!(faults.blocking(PassOf::Sweeper(SweepKind::Calls)).is_some());
}

#[test]
fn a_new_block_on_a_pass_replaces_the_one_set_before() {
    let faults = Faults::default();
    let replaced = faults.block_pass_of(PassOf::Reaper(ExpiryKind::Queue));
    let current = faults.block_pass_of(PassOf::Reaper(ExpiryKind::Queue));

    assert!(
        faults
            .blocking(PassOf::Reaper(ExpiryKind::Queue))
            .is_some_and(|found| Arc::ptr_eq(&found, &current) && !Arc::ptr_eq(&found, &replaced))
    );
}

#[tokio::test]
async fn a_block_holds_the_thread_that_entered_it_until_released_and_counts_the_entry() {
    let block = Arc::new(Block::closed());
    let entering = tokio::task::spawn_blocking({
        let block = Arc::clone(&block);
        move || block.enter()
    });

    tokio::time::timeout(std::time::Duration::from_secs(20), block.until_entered(1))
        .await
        .expect("the thread entered the block");

    assert_eq!(block.entered(), 1);
    assert!(
        !entering.is_finished(),
        "the thread is held inside the block"
    );
    block.release();
    entering
        .await
        .expect("the thread left the block once released");
}

#[test]
fn a_released_block_lets_every_later_entry_through() {
    let block = Block::closed();
    block.release();

    block.enter();
    block.enter();

    assert_eq!(block.entered(), 2);
}

#[test]
fn panic_pass_of_panics_exactly_the_next_n_passes_of_that_pass_only() {
    let faults = Faults::default();

    faults.panic_pass_of(PassOf::Reaper(ExpiryKind::Queue), 2);

    let queue = PassOf::Reaper(ExpiryKind::Queue);
    assert_eq!(
        [
            faults.take_panic(PassOf::Reaper(ExpiryKind::Dispatch)),
            faults.take_panic(queue),
            faults.take_panic(queue),
            faults.take_panic(queue),
        ],
        [false, true, true, false]
    );
}

#[test]
fn panic_pass_of_replaces_the_remaining_count_of_its_pass() {
    let faults = Faults::default();
    faults.panic_pass_of(PassOf::Sweeper(SweepKind::Nodes), 5);

    faults.panic_pass_of(PassOf::Sweeper(SweepKind::Nodes), 1);

    let nodes = PassOf::Sweeper(SweepKind::Nodes);
    assert_eq!(
        [faults.take_panic(nodes), faults.take_panic(nodes)],
        [true, false]
    );
}

#[test]
fn a_hold_on_a_pass_is_found_for_that_pass_and_no_other() {
    let faults = Faults::default();

    let hold = faults.hold_pass_of(PassOf::Reaper(ExpiryKind::Queue));

    assert!(
        faults
            .pass_hold(PassOf::Reaper(ExpiryKind::Queue))
            .is_some_and(|found| Arc::ptr_eq(&found, &hold))
    );
    assert!(
        faults
            .pass_hold(PassOf::Reaper(ExpiryKind::Dispatch))
            .is_none()
    );
    assert!(
        faults
            .pass_hold(PassOf::Sweeper(SweepKind::Calls))
            .is_none()
    );
}

const WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn spawned_at(hold: &Arc<Hold>) -> tokio::task::JoinHandle<()> {
    tokio::spawn({
        let hold = Arc::clone(hold);
        async move { hold.pass().await }
    })
}

#[tokio::test(start_paused = true)]
async fn a_call_waiting_at_a_hold_is_not_abandoned() {
    let hold = Arc::new(Hold::closed());
    let waiting = spawned_at(&hold);

    tokio::time::timeout(WAIT, hold.until_calls(1))
        .await
        .expect("the call reached the hold");

    assert_eq!(hold.abandoned(), 0);
    waiting.abort();
}

#[tokio::test(start_paused = true)]
async fn a_call_let_through_a_hold_is_not_abandoned() {
    let hold = Arc::new(Hold::closed());
    let passing = spawned_at(&hold);
    tokio::time::timeout(WAIT, hold.until_calls(1))
        .await
        .expect("the call reached the hold");

    hold.release();

    passing.await.expect("the call completed");
    assert_eq!(hold.abandoned(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_call_dropped_while_it_waits_at_a_hold_is_abandoned() {
    let hold = Arc::new(Hold::closed());
    let waiting = spawned_at(&hold);
    tokio::time::timeout(WAIT, hold.until_calls(1))
        .await
        .expect("the call reached the hold");

    waiting.abort();

    tokio::time::timeout(WAIT, hold.until_abandoned(1))
        .await
        .expect("the call was dropped at the hold");
    assert!(waiting.await.expect_err("it was aborted").is_cancelled());
    assert_eq!(hold.abandoned(), 1);
}

fn second(seconds: i64) -> Ts {
    Ts::try_from(seconds * 1_000_000).expect("an instant")
}

fn entry(name: &str) -> ExpiryId {
    ExpiryId::try_from(name.to_owned()).expect("an id")
}

fn taken() -> BTreeSet<ExpiryId> {
    [entry("taken")].into()
}

#[test]
fn an_ack_time_is_kept_once_for_a_kind_whose_claim_panicked_and_the_first_one_stays() {
    let faults = Faults::default();
    faults.record_claimed_at(ExpiryKind::Queue, second(7), taken());

    faults.record_acked_at(ExpiryKind::Queue, &[entry("taken")], second(12));
    faults.record_acked_at(ExpiryKind::Queue, &[entry("taken")], second(20));

    assert_eq!(faults.acked_at_of(ExpiryKind::Queue), Some(second(12)));
}

#[test]
fn an_ack_time_is_not_kept_for_a_kind_whose_claim_did_not_panic() {
    let faults = Faults::default();
    faults.record_claimed_at(ExpiryKind::Queue, second(7), taken());

    faults.record_acked_at(ExpiryKind::Dispatch, &[entry("taken")], second(12));

    assert_eq!(faults.acked_at_of(ExpiryKind::Dispatch), None);
    assert_eq!(faults.acked_at_of(ExpiryKind::Queue), None);
}

#[test]
fn an_ack_time_is_not_kept_for_an_ack_that_names_no_entry_the_claim_took() {
    let faults = Faults::default();
    faults.record_claimed_at(ExpiryKind::Queue, second(7), taken());

    faults.record_acked_at(ExpiryKind::Queue, &[entry("other")], second(12));
    faults.record_acked_at(ExpiryKind::Queue, &[], second(13));

    assert_eq!(faults.acked_at_of(ExpiryKind::Queue), None);
    assert!(!faults.awaits_ack_time(ExpiryKind::Queue, &[entry("other")]));
    assert!(faults.awaits_ack_time(ExpiryKind::Queue, &[entry("other"), entry("taken")]));
}

#[test]
fn the_step_and_admission_seams_find_the_hold_they_installed_and_no_other() {
    let faults = Faults::default();
    assert!(faults.admission_hold().is_none());
    assert!(faults.group_count_hold().is_none());
    assert!(faults.limited_step_hold().is_none());

    let admissions = faults.hold_admissions();
    let counts = faults.hold_group_counts();
    let steps = faults.hold_limited_steps();

    let is = |found: Option<Arc<Hold>>, hold: &Arc<Hold>| {
        found.is_some_and(|found| Arc::ptr_eq(&found, hold))
    };
    assert!(is(faults.admission_hold(), &admissions));
    assert!(is(faults.group_count_hold(), &counts));
    assert!(is(faults.limited_step_hold(), &steps));
    assert!(!is(faults.admission_hold(), &counts));
    assert!(!is(faults.limited_step_hold(), &admissions));
}

#[test]
fn a_new_hold_of_a_seam_replaces_the_old_one() {
    let faults = Faults::default();
    let first = faults.hold_limited_steps();

    let second = faults.hold_limited_steps();

    assert!(
        faults
            .limited_step_hold()
            .is_some_and(|found| Arc::ptr_eq(&found, &second) && !Arc::ptr_eq(&found, &first))
    );
}

#[test]
fn lose_step_answers_loses_exactly_the_next_n_answers_whatever_the_step() {
    let faults = Faults::default();
    faults.lose_step_answers(2);

    assert!(faults.take_lost_step_answer(false));
    assert!(faults.take_lost_step_answer(true));
    assert!(!faults.take_lost_step_answer(false));
}

#[test]
fn lose_limited_step_answers_loses_only_the_answers_of_limited_steps() {
    let faults = Faults::default();
    faults.lose_limited_step_answers(1);

    assert!(
        !faults.take_lost_step_answer(false),
        "an unlimited step keeps its answer"
    );
    assert!(faults.take_lost_step_answer(true));
    assert!(
        !faults.take_lost_step_answer(true),
        "one answer was to be lost"
    );
}

#[test]
fn lose_step_answers_replaces_the_remaining_count_and_zero_loses_none() {
    let faults = Faults::default();
    faults.lose_step_answers(5);

    faults.lose_step_answers(0);

    assert!(!faults.take_lost_step_answer(true));
}

#[test]
fn fail_admissions_fails_exactly_the_next_n_admissions() {
    let faults = Faults::default();
    faults.fail_admissions(2);

    assert!(faults.take_failed_admission());
    assert!(faults.take_failed_admission());
    assert!(!faults.take_failed_admission());
}

#[test]
fn fail_admissions_replaces_the_remaining_count() {
    let faults = Faults::default();
    faults.fail_admissions(5);

    faults.fail_admissions(1);

    assert!(faults.take_failed_admission());
    assert!(!faults.take_failed_admission());
}

#[tokio::test]
async fn a_call_at_the_hold_of_limited_steps_waits_until_released() {
    let faults = Faults::default();
    let hold = faults.hold_limited_steps();
    let waiting = spawned_at(&hold);
    tokio::time::timeout(WAIT, hold.until_calls(1))
        .await
        .expect("the call reached the hold");
    assert!(!waiting.is_finished());

    hold.release();

    tokio::time::timeout(WAIT, waiting)
        .await
        .expect("the call passed once released")
        .unwrap();
}

#[test]
fn stamped_times_are_followed_only_once_asked_for() {
    let faults = Faults::default();
    assert!(!faults.follows_stamped_times());

    faults.follow_stamped_times();

    assert!(faults.follows_stamped_times());
}
