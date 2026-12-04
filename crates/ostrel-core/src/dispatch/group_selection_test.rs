use std::cell::RefCell;
use std::collections::BTreeSet;

use ostrel_proto::identifiers::GroupNameError;
use ostrel_proto::ostrel::group_selection::Mode;
use ostrel_proto::ostrel::internal::v1::policy_snapshot;

use super::*;

fn group(name: &str, live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: name.parse().expect("the test group name is valid"),
        live_registrations,
        advertised_credits,
    }
}

fn preferred(groups: &[&str]) -> GroupSelection {
    GroupSelection::Preferred(
        groups
            .iter()
            .map(|name| name.parse().expect("the test group name is valid"))
            .collect(),
    )
}

fn targeted(group: &str) -> GroupSelection {
    GroupSelection::Targeted(group.parse().expect("the test group name is valid"))
}

/// A draw that always answers `index`, and records the bounds it was given.
struct ScriptedDraw {
    index: usize,
    bounds: RefCell<Vec<usize>>,
}

impl ScriptedDraw {
    fn new(index: usize) -> Self {
        Self {
            index,
            bounds: RefCell::new(Vec::new()),
        }
    }

    fn draw(&self) -> GroupDraw<'_> {
        GroupDraw {
            below: &|bound| {
                self.bounds.borrow_mut().push(bound.get());
                self.index
            },
        }
    }

    fn bounds(&self) -> Vec<usize> {
        self.bounds.borrow().clone()
    }
}

fn names(candidates: &[&GroupInfo]) -> Vec<String> {
    candidates
        .iter()
        .map(|info| info.group.to_string())
        .collect()
}

fn selected(selection: &GroupSelection, members: &[GroupInfo], index: usize) -> Option<String> {
    let draw = ScriptedDraw::new(index);
    selection
        .select(members, &draw.draw())
        .map(|info| info.group.to_string())
}

#[test]
fn any_admits_the_groups_with_a_live_registration_and_credits() {
    let members = [group("eu", 1, 0), group("us", 2, 5), group("ap", 0, 9)];

    let candidates = GroupSelection::Any.candidates(&members);

    assert_eq!(names(&candidates), vec!["us"]);
}

#[test]
fn any_admits_every_live_group_when_no_group_advertises_credits() {
    let members = [group("eu", 1, 0), group("us", 2, 0), group("ap", 0, 0)];

    let candidates = GroupSelection::Any.candidates(&members);

    assert_eq!(names(&candidates), vec!["eu", "us"]);
}

#[test]
fn any_selects_the_candidate_the_draw_names() {
    let members = [group("eu", 1, 4), group("us", 1, 4), group("ap", 0, 4)];
    let draw = ScriptedDraw::new(1);

    let group = GroupSelection::Any.select(&members, &draw.draw());

    assert_eq!(
        group.map(|info| info.group.to_string()),
        Some("us".to_owned())
    );
    assert_eq!(
        draw.bounds(),
        vec![2],
        "the draw sees one bound per candidate"
    );
}

#[test]
fn any_selects_each_of_its_candidates() {
    let members = [group("eu", 1, 4), group("us", 1, 4)];

    assert_eq!(
        selected(&GroupSelection::Any, &members, 0),
        Some("eu".to_owned())
    );
    assert_eq!(
        selected(&GroupSelection::Any, &members, 1),
        Some("us".to_owned())
    );
}

#[test]
fn any_selects_nothing_without_a_live_registration() {
    let none: [GroupInfo; 0] = [];
    let lost = [group("eu", 0, 9)];

    assert_eq!(
        GroupSelection::Any.candidates(&none),
        Vec::<&GroupInfo>::new()
    );
    assert_eq!(selected(&GroupSelection::Any, &none, 0), None);
    assert_eq!(selected(&GroupSelection::Any, &lost, 0), None);
}

#[test]
fn a_draw_at_or_above_its_bound_still_selects_a_candidate() {
    let members = [group("eu", 1, 4), group("us", 1, 4)];

    assert_eq!(
        selected(&GroupSelection::Any, &members, 7),
        Some("us".to_owned())
    );
}

#[test]
fn the_uniform_draw_answers_a_number_below_its_bound() {
    let bound = NonZeroUsize::new(3).expect("3 is not zero");

    let drawn: BTreeSet<usize> = (0..200)
        .map(|_| (GroupDraw::UNIFORM.below)(bound))
        .collect();

    assert!(
        drawn.iter().all(|index| *index < bound.get()),
        "every draw is below the bound: {drawn:?}"
    );
    assert!(
        drawn.len() > 1,
        "the draw answers more than one index: {drawn:?}"
    );
}

#[test]
fn preferred_admits_its_groups_in_the_order_they_are_preferred() {
    let members = [group("eu", 1, 5), group("us", 2, 5)];

    let candidates = preferred(&["us", "eu"]).candidates(&members);

    assert_eq!(names(&candidates), vec!["us", "eu"]);
}

#[test]
fn preferred_selects_the_first_of_its_groups_with_credits() {
    let members = [group("eu", 1, 5), group("us", 2, 0)];

    assert_eq!(
        selected(&preferred(&["us", "eu"]), &members, 0),
        Some("eu".to_owned())
    );
}

#[test]
fn preferred_selects_the_first_of_its_live_groups_when_none_advertises_credits() {
    let members = [group("eu", 1, 0), group("us", 2, 0)];

    assert_eq!(
        selected(&preferred(&["us", "eu"]), &members, 0),
        Some("us".to_owned())
    );
}

#[test]
fn preferred_never_selects_a_group_outside_its_order() {
    let members = [group("ap", 3, 9)];

    assert_eq!(preferred(&["us", "eu"]).candidates(&members), Vec::new());
    assert_eq!(selected(&preferred(&["us", "eu"]), &members, 0), None);
}

#[test]
fn preferred_without_a_group_selects_nothing() {
    let members = [group("eu", 1, 5)];

    assert_eq!(selected(&preferred(&[]), &members, 0), None);
}

#[test]
fn targeted_selects_the_group_the_call_is_pinned_to() {
    let members = [group("eu", 1, 9), group("tenant-acme", 1, 1)];

    assert_eq!(
        selected(&targeted("tenant-acme"), &members, 0),
        Some("tenant-acme".to_owned())
    );
}

#[test]
fn targeted_selects_its_group_even_without_credits() {
    let members = [group("tenant-acme", 1, 0)];

    let group = targeted("tenant-acme").select(&members, &ScriptedDraw::new(0).draw());

    assert_eq!(group, Some(&group_info(&members, "tenant-acme")));
}

#[test]
fn targeted_selects_nothing_when_its_group_has_no_live_registration() {
    let members = [group("tenant-acme", 0, 5), group("eu", 1, 5)];

    assert_eq!(selected(&targeted("tenant-acme"), &members, 0), None);
}

fn group_info(members: &[GroupInfo], name: &str) -> GroupInfo {
    members
        .iter()
        .find(|info| info.group.as_str() == name)
        .expect("the test membership has the group")
        .clone()
}

fn snapshot(
    mode: Mode,
    preferred: &[&str],
    target: Option<&str>,
) -> policy_snapshot::GroupSelection {
    policy_snapshot::GroupSelection {
        mode: mode.into(),
        preferred: preferred.iter().map(|name| (*name).to_owned()).collect(),
        target: target.map(ToOwned::to_owned),
    }
}

#[test]
fn a_snapshot_of_any_selects_any_group() {
    let read = GroupSelection::of_snapshot(&snapshot(Mode::Any, &[], None));

    assert_eq!(read, Ok(GroupSelection::Any));
}

#[test]
fn a_snapshot_of_preferred_keeps_the_order_of_its_groups() {
    let read = GroupSelection::of_snapshot(&snapshot(Mode::Preferred, &["us", "eu"], None));

    assert_eq!(read, Ok(preferred(&["us", "eu"])));
}

#[test]
fn a_snapshot_of_targeted_does_not_keep_the_group_the_call_was_pinned_to() {
    let computed = GroupSelection::of_snapshot(&snapshot(Mode::Targeted, &[], Some("'eu'")));
    let from_the_caller = GroupSelection::of_snapshot(&snapshot(Mode::Targeted, &[], None));

    assert_eq!(computed, Err(GroupSelectionError::TargetGroupUnknown));
    assert_eq!(
        from_the_caller,
        Err(GroupSelectionError::TargetGroupUnknown)
    );
}

#[test]
fn a_snapshot_without_a_known_mode_is_refused() {
    let unspecified = GroupSelection::of_snapshot(&snapshot(Mode::Unspecified, &[], None));
    let unknown = GroupSelection::of_snapshot(&policy_snapshot::GroupSelection {
        mode: 77,
        ..snapshot(Mode::Any, &[], None)
    });

    assert_eq!(
        unspecified,
        Err(GroupSelectionError::UnknownMode { value: 0 })
    );
    assert_eq!(unknown, Err(GroupSelectionError::UnknownMode { value: 77 }));
}

#[test]
fn a_snapshot_that_prefers_something_that_is_not_a_group_name_is_refused() {
    let read =
        GroupSelection::of_snapshot(&snapshot(Mode::Preferred, &["eu", "Not A Group"], None));

    assert_eq!(
        read,
        Err(GroupSelectionError::PreferredNotAGroup {
            name: "Not A Group".to_owned(),
            error: GroupNameError::InvalidFirstCharacter { character: 'N' },
        })
    );
}
