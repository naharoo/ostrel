use super::StepTape;

async fn step(tape: &StepTape) {
    tape.take(async {}).await;
}

#[tokio::test]
async fn steps_awaited_one_after_another_are_sequential() {
    let tape = StepTape::default();

    step(&tape).await;
    step(&tape).await;
    step(&tape).await;

    assert_eq!((tape.steps(), tape.sequential_steps()), (3, 3));
}

#[tokio::test]
async fn steps_awaited_together_are_one_step_deep() {
    let tape = StepTape::default();

    tokio::join!(step(&tape), step(&tape), step(&tape), step(&tape));

    assert_eq!((tape.steps(), tape.sequential_steps()), (4, 1));
}

#[tokio::test]
async fn a_set_of_steps_together_between_two_single_ones_adds_one() {
    let tape = StepTape::default();

    step(&tape).await;
    tokio::join!(step(&tape), step(&tape));
    step(&tape).await;

    assert_eq!((tape.steps(), tape.sequential_steps()), (4, 3));
}

#[tokio::test]
async fn an_empty_tape_has_no_steps_and_clearing_forgets_them() {
    let tape = StepTape::default();
    assert_eq!((tape.steps(), tape.sequential_steps()), (0, 0));

    step(&tape).await;
    tape.clear();

    assert_eq!((tape.steps(), tape.sequential_steps()), (0, 0));
}
