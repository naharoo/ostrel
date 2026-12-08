use super::*;

const LONG: Duration = Duration::from_secs(3_600);

#[test]
fn iterations_within_the_allowance_are_not_interrupted() {
    let budget = EvaluationBudget::new(2, LONG);
    assert!(!budget.is_interrupted());
    assert!(!budget.is_interrupted());
    assert_eq!(budget.exhaustion(), None);
}

#[test]
fn the_iteration_past_the_allowance_exhausts_cost() {
    let budget = EvaluationBudget::new(2, LONG);
    budget.is_interrupted();
    budget.is_interrupted();
    assert!(budget.is_interrupted());
    assert_eq!(budget.exhaustion(), Some(Exhaustion::Cost));
}

#[test]
fn zero_allowance_interrupts_the_first_iteration() {
    let budget = EvaluationBudget::new(0, LONG);
    assert!(budget.is_interrupted());
    assert_eq!(budget.exhaustion(), Some(Exhaustion::Cost));
}

#[test]
fn an_iteration_after_the_deadline_exhausts_time() {
    let budget = EvaluationBudget::new(10, Duration::ZERO);
    assert!(budget.is_interrupted());
    assert_eq!(budget.exhaustion(), Some(Exhaustion::Time));
}

#[test]
fn a_timeout_too_large_to_add_to_an_instant_never_expires_by_time() {
    let budget = EvaluationBudget::new(2, Duration::MAX);
    assert!(!budget.is_interrupted());
    assert!(!budget.is_interrupted());
    assert_eq!(budget.exhaustion(), None);
}

#[test]
fn a_timeout_too_large_to_add_to_an_instant_still_bounds_cost() {
    let budget = EvaluationBudget::new(1, Duration::MAX);
    assert!(!budget.is_interrupted());
    assert!(budget.is_interrupted());
    assert_eq!(budget.exhaustion(), Some(Exhaustion::Cost));
}

#[test]
fn exhaustion_is_sticky() {
    let budget = EvaluationBudget::new(0, LONG);
    budget.is_interrupted();
    assert!(budget.is_interrupted());
    assert_eq!(budget.exhaustion(), Some(Exhaustion::Cost));
}
