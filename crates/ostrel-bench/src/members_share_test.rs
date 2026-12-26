use crate::claim_cost::ClaimWindow;

use super::{RESPONDERS, ShareError, share_line, share_of};

fn window(scripts: u64, commands: u64, script_usec: u64) -> ClaimWindow {
    ClaimWindow {
        scripts,
        commands,
        script_usec,
    }
}

#[test]
fn the_admission_is_measured_with_sixty_responders_on_the_op() {
    assert_eq!(RESPONDERS, 60);
}

#[test]
fn the_share_is_each_figure_of_the_members_script_over_that_of_the_whole_admission_in_tenths_of_a_percent()
 {
    let share = share_of(window(1, 61, 300), window(2, 40, 700)).unwrap();

    assert_eq!(share.micros_tenths, 300);
    assert_eq!(share.commands_tenths, 603);
}

#[test]
fn a_members_script_that_ran_nothing_is_no_share_and_one_that_ran_alone_is_all_of_it() {
    let none = share_of(window(0, 0, 0), window(2, 40, 700)).unwrap();
    let alone = share_of(window(1, 61, 300), window(0, 0, 0)).unwrap();

    assert_eq!((none.micros_tenths, none.commands_tenths), (0, 0));
    assert_eq!((alone.micros_tenths, alone.commands_tenths), (1_000, 1_000));
}

#[test]
fn an_admission_in_which_nothing_ran_has_no_share_and_says_which_figure_is_missing() {
    assert_eq!(
        share_of(window(0, 0, 0), window(0, 5, 0)),
        Err(ShareError::NoTime)
    );
    assert_eq!(
        share_of(window(0, 0, 9), window(0, 0, 0)),
        Err(ShareError::NoCommands)
    );
    assert_eq!(
        ShareError::NoTime.to_string(),
        "the scripts of the admission took no time: there is no share to tell"
    );
    assert_eq!(
        ShareError::NoCommands.to_string(),
        "the scripts of the admission ran no command: there is no share to tell"
    );
}

#[test]
fn the_line_says_the_percentage_of_time_and_of_commands_with_the_figures_behind_them() {
    let members = window(1, 61, 300);
    let others = window(2, 40, 700);

    assert_eq!(
        share_line(&members, &others).unwrap(),
        "members share of an admission with 60 Responders: 30.0 % of 1000 us of script time (300 of 1000), 60.3 % of 101 commands (61 of 101); 3 scripts in all"
    );
}
