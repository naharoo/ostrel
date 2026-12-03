use super::*;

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
