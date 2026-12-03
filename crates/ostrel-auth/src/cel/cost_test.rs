use cel::Env;

use super::*;

fn estimate(source: &str) -> CostEstimate {
    CostEstimate::of(Env::stdlib().compile(source).unwrap().expression())
}

#[test]
fn a_literal_costs_one() {
    assert_eq!(
        estimate("true"),
        CostEstimate {
            single_pass: 1,
            per_iteration: 0
        }
    );
}

#[test]
fn every_operand_and_operator_costs_one() {
    assert_eq!(
        estimate("a == 'x' && b.c == 'y'"),
        CostEstimate {
            single_pass: 8,
            per_iteration: 0
        }
    );
}

#[test]
fn a_call_costs_its_receiver_and_arguments() {
    assert_eq!(
        estimate("a.startsWith('x')"),
        CostEstimate {
            single_pass: 3,
            per_iteration: 0
        }
    );
}

#[test]
fn list_and_map_literals_cost_their_elements() {
    assert_eq!(
        estimate("[a, b] == {'k': c}"),
        CostEstimate {
            single_pass: 7,
            per_iteration: 0
        }
    );
}

#[test]
fn a_comprehension_has_a_positive_iteration_cost() {
    let estimate = estimate("xs.all(x, x > 0)");
    assert!(estimate.per_iteration > 0);
    assert!(estimate.single_pass > estimate.per_iteration);
}

#[test]
fn nested_comprehension_iteration_cost_includes_the_inner_comprehension() {
    let outer = estimate("xs.all(x, ys.all(y, y > x))");
    let inner = estimate("ys.all(y, y > x)");
    assert!(outer.per_iteration > inner.single_pass);
}

#[test]
fn allowance_divides_the_remaining_budget_by_the_iteration_cost() {
    let estimate = CostEstimate {
        single_pass: 10,
        per_iteration: 4,
    };
    assert_eq!(estimate.iteration_allowance(30), Some(5));
}

#[test]
fn allowance_is_zero_when_one_pass_exhausts_the_budget() {
    let estimate = CostEstimate {
        single_pass: 10,
        per_iteration: 4,
    };
    assert_eq!(estimate.iteration_allowance(10), Some(0));
}

#[test]
fn allowance_is_none_when_one_pass_exceeds_the_budget() {
    let estimate = CostEstimate {
        single_pass: 11,
        per_iteration: 4,
    };
    assert_eq!(estimate.iteration_allowance(10), None);
}

#[test]
fn allowance_is_unbounded_without_comprehensions() {
    let estimate = CostEstimate {
        single_pass: 3,
        per_iteration: 0,
    };
    assert_eq!(estimate.iteration_allowance(10), Some(u64::MAX));
}

#[test]
fn a_message_construction_costs_its_field_values() {
    assert_eq!(
        estimate("acme.Item{sku: 'a', count: n}"),
        CostEstimate {
            single_pass: 3,
            per_iteration: 0
        }
    );
}
