use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::Duration;

use ostrel_backend::types::{GroupLimits, InstancePreference};
use ostrel_gateway_proto::identifiers::{GroupName, GroupNameError};
use ostrel_gateway_proto::ostrel::group_selection::Mode;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::{self, GroupLimits as WireGroupLimits};

use super::*;

fn group(name: &str, live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: name.parse().expect("the test group name is valid"),
        live_registrations,
        advertised_credits,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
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

fn names(candidates: &[&GroupInfo]) -> Vec<String> {
    candidates
        .iter()
        .map(|info| info.group.to_string())
        .collect()
}

/// The group the selection takes when the draw answers `index`.
fn selected(selection: &GroupSelection, members: &[GroupInfo], index: usize) -> Option<String> {
    let draw = move |_bound: NonZeroUsize| index;
    selection
        .select(
            members,
            &GroupLimits::default(),
            &GroupDraw { below: &draw },
        )
        .map(|info| info.group.to_string())
}

fn running(name: &str, advertised_credits: u64, running_attempts: u64) -> GroupInfo {
    GroupInfo {
        running_attempts,
        ..group(name, 1, advertised_credits)
    }
}

fn limits(default_limit: Option<u32>, per_group: &[(&str, u32)]) -> GroupLimits {
    GroupLimits::parse(Some(&WireGroupLimits {
        default_limit,
        per_group: per_group
            .iter()
            .map(|(name, limit)| ((*name).to_owned(), *limit))
            .collect(),
    }))
    .expect("the test limits are valid")
}

fn selected_under(
    selection: &GroupSelection,
    members: &[GroupInfo],
    limits: &GroupLimits,
    index: usize,
) -> Option<String> {
    let draw = move |_bound: NonZeroUsize| index;
    selection
        .select(members, limits, &GroupDraw { below: &draw })
        .map(|info| info.group.to_string())
}

#[test]
fn preferred_falls_to_the_next_group_when_the_first_is_at_its_limit() {
    let members = [running("a", 5, 2), running("b", 5, 0)];

    let chosen = selected_under(&preferred(&["a", "b"]), &members, &limits(Some(2), &[]), 0);

    assert_eq!(chosen, Some("b".to_owned()));
}

#[test]
fn a_group_one_under_its_limit_still_has_room() {
    let members = [running("a", 5, 1), running("b", 5, 0)];

    let chosen = selected_under(&preferred(&["a", "b"]), &members, &limits(Some(2), &[]), 0);

    assert_eq!(chosen, Some("a".to_owned()));
}

#[test]
fn a_group_past_its_limit_by_a_stale_count_has_no_room() {
    let members = [running("a", 5, 3), running("b", 5, 0)];

    let chosen = selected_under(&preferred(&["a", "b"]), &members, &limits(Some(2), &[]), 0);

    assert_eq!(chosen, Some("b".to_owned()));
}

#[test]
fn any_never_draws_a_group_at_its_limit_while_another_has_room() {
    let members = [running("a", 5, 2), running("b", 5, 1), running("c", 5, 2)];

    let draws: Vec<Option<String>> = (0..4)
        .map(|index| selected_under(&GroupSelection::Any, &members, &limits(Some(2), &[]), index))
        .collect();

    assert_eq!(draws, vec![Some("b".to_owned()); 4]);
}

#[test]
fn every_group_at_its_limit_is_a_candidate_as_it_is_without_credits() {
    let members = [running("a", 5, 2), running("b", 5, 2)];
    let limits = limits(Some(2), &[]);

    assert_eq!(
        names(&GroupSelection::Any.candidates(&members, &limits)),
        vec!["a", "b"]
    );
    assert_eq!(
        selected_under(&preferred(&["b", "a"]), &members, &limits, 0),
        Some("b".to_owned())
    );
}

#[test]
fn a_group_at_its_limit_that_advertises_credit_outranks_a_group_with_room_and_no_credit() {
    let members = [running("a", 5, 2), running("b", 0, 0)];

    for selection in [
        GroupSelection::Any,
        preferred(&["b", "a"]),
        preferred(&["a", "b"]),
    ] {
        let candidates = selection.candidates(&members, &limits(Some(2), &[]));

        assert_eq!(names(&candidates), vec!["a"], "{selection:?}");
    }
}

#[test]
fn any_draws_only_among_the_groups_that_advertise_credit_when_none_has_room() {
    let members = [running("a", 5, 2), running("b", 0, 0), running("c", 1, 2)];

    let draws: Vec<Option<String>> = (0..4)
        .map(|index| selected_under(&GroupSelection::Any, &members, &limits(Some(2), &[]), index))
        .collect();

    assert_eq!(
        draws,
        vec![
            Some("a".to_owned()),
            Some("c".to_owned()),
            Some("a".to_owned()),
            Some("c".to_owned())
        ]
    );
}

#[test]
fn preferred_takes_the_first_group_that_advertises_credit_when_none_has_room() {
    let members = [running("a", 0, 2), running("b", 3, 2), running("c", 5, 2)];

    assert_eq!(
        selected_under(
            &preferred(&["a", "b", "c"]),
            &members,
            &limits(Some(2), &[]),
            0
        ),
        Some("b".to_owned())
    );
}

#[test]
fn every_group_without_credit_is_a_candidate_whether_or_not_it_has_room() {
    let members = [running("a", 0, 2), running("b", 0, 0)];

    for selection in [GroupSelection::Any, preferred(&["a", "b"])] {
        let candidates = selection.candidates(&members, &limits(Some(2), &[]));

        assert_eq!(names(&candidates), vec!["a", "b"], "{selection:?}");
    }
}

#[test]
fn a_group_with_credit_and_room_still_outranks_one_with_credit_at_its_limit() {
    let members = [running("a", 5, 2), running("b", 1, 1)];

    let candidates = preferred(&["a", "b"]).candidates(&members, &limits(Some(2), &[]));

    assert_eq!(names(&candidates), vec!["b"]);
}

#[test]
fn targeted_ignores_credit_and_room_of_other_groups() {
    let members = [running("a", 0, 2), running("b", 5, 0)];

    assert_eq!(
        selected_under(&targeted("a"), &members, &limits(Some(2), &[]), 0),
        Some("a".to_owned())
    );
}

#[test]
fn a_group_with_room_but_no_credits_is_passed_over_for_one_with_both() {
    let members = [running("a", 0, 0), running("b", 5, 1)];

    let candidates = GroupSelection::Any.candidates(&members, &limits(Some(2), &[]));

    assert_eq!(names(&candidates), vec!["b"]);
}

#[test]
fn a_groups_own_limit_replaces_the_default() {
    let members = [running("a", 5, 2), running("b", 5, 1)];
    let limits = limits(Some(1), &[("a", 3)]);

    let candidates = GroupSelection::Any.candidates(&members, &limits);

    assert_eq!(names(&candidates), vec!["a"]);
}

#[test]
fn a_group_without_a_limit_never_lacks_room() {
    let members = [running("a", 5, 1_000), running("b", 5, 2)];
    let limits = limits(None, &[("b", 2)]);

    let candidates = GroupSelection::Any.candidates(&members, &limits);

    assert_eq!(names(&candidates), vec!["a"]);
}

#[test]
fn targeted_selects_its_group_though_the_group_is_at_its_limit() {
    let members = [running("a", 5, 2), running("b", 5, 0)];

    let chosen = selected_under(&targeted("a"), &members, &limits(Some(2), &[]), 0);

    assert_eq!(chosen, Some("a".to_owned()));
}

#[test]
fn any_admits_the_groups_with_a_live_registration_and_credits() {
    let members = [group("eu", 1, 0), group("us", 2, 5), group("ap", 0, 9)];

    let candidates = GroupSelection::Any.candidates(&members, &GroupLimits::default());

    assert_eq!(names(&candidates), vec!["us"]);
}

#[test]
fn any_admits_every_live_group_when_no_group_advertises_credits() {
    let members = [group("eu", 1, 0), group("us", 2, 0), group("ap", 0, 0)];

    let candidates = GroupSelection::Any.candidates(&members, &GroupLimits::default());

    assert_eq!(names(&candidates), vec!["eu", "us"]);
}

#[test]
fn any_selects_the_candidate_the_draw_names() {
    let members = [group("eu", 1, 4), group("us", 1, 4), group("ap", 0, 4)];
    let bounds = Mutex::new(Vec::new());
    let draw = |bound: NonZeroUsize| {
        bounds.lock().unwrap().push(bound.get());
        1
    };

    let group = GroupSelection::Any.select(
        &members,
        &GroupLimits::default(),
        &GroupDraw { below: &draw },
    );

    assert_eq!(
        group.map(|info| info.group.to_string()),
        Some("us".to_owned())
    );
    assert_eq!(
        bounds.into_inner().unwrap(),
        vec![2],
        "the draw is bounded by the number of candidates"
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
        GroupSelection::Any.candidates(&none, &GroupLimits::default()),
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

    let candidates = preferred(&["us", "eu"]).candidates(&members, &GroupLimits::default());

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

    assert_eq!(
        preferred(&["us", "eu"]).candidates(&members, &GroupLimits::default()),
        Vec::<&GroupInfo>::new()
    );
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

    let draw = |_bound: NonZeroUsize| 0;
    let group = targeted("tenant-acme").select(
        &members,
        &GroupLimits::default(),
        &GroupDraw { below: &draw },
    );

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
        prefer_instance_labels: std::collections::HashMap::new(),
        prefer_instance_wait_ms: 0,
        mode: mode.into(),
        preferred: preferred.iter().map(|name| (*name).to_owned()).collect(),
        target: target.map(ToOwned::to_owned),
    }
}

#[test]
fn a_record_of_any_selects_any_group() {
    let read = GroupSelection::of_record(&snapshot(Mode::Any, &[], None), None);

    assert_eq!(read, Ok(GroupSelection::Any));
}

#[test]
fn a_record_of_preferred_keeps_the_order_of_its_groups() {
    let read = GroupSelection::of_record(&snapshot(Mode::Preferred, &["us", "eu"], None), None);

    assert_eq!(read, Ok(preferred(&["us", "eu"])));
}

#[test]
fn a_record_of_targeted_selects_the_group_it_is_pinned_to() {
    let pinned: GroupName = "tenant-acme".parse().expect("the test group name is valid");

    let computed = GroupSelection::of_record(
        &snapshot(Mode::Targeted, &[], Some("'tenant-' + tenant")),
        Some(pinned.clone()),
    );
    let from_the_caller =
        GroupSelection::of_record(&snapshot(Mode::Targeted, &[], None), Some(pinned.clone()));

    assert_eq!(computed, Ok(GroupSelection::Targeted(pinned.clone())));
    assert_eq!(from_the_caller, Ok(GroupSelection::Targeted(pinned)));
}

#[test]
fn a_record_of_targeted_that_names_no_pinned_group_is_refused() {
    let read = GroupSelection::of_record(&snapshot(Mode::Targeted, &[], Some("'eu'")), None);

    assert_eq!(read, Err(GroupSelectionError::TargetGroupUnknown));
}

#[test]
fn a_record_without_a_known_mode_is_refused() {
    let unspecified = GroupSelection::of_record(&snapshot(Mode::Unspecified, &[], None), None);
    let unknown = GroupSelection::of_record(
        &policy_snapshot::GroupSelection {
            mode: 77,
            ..snapshot(Mode::Any, &[], None)
        },
        None,
    );

    assert_eq!(
        unspecified,
        Err(GroupSelectionError::UnknownMode { value: 0 })
    );
    assert_eq!(unknown, Err(GroupSelectionError::UnknownMode { value: 77 }));
}

#[test]
fn a_record_that_prefers_something_that_is_not_a_group_name_is_refused() {
    let read = GroupSelection::of_record(
        &snapshot(Mode::Preferred, &["eu", "Not A Group"], None),
        None,
    );

    assert_eq!(
        read,
        Err(GroupSelectionError::PreferredNotAGroup {
            name: "Not A Group".to_owned(),
            error: GroupNameError::InvalidFirstCharacter { character: 'N' },
        })
    );
}

#[test]
fn the_groups_an_invocation_can_be_claimed_from_follow_the_selection() {
    let eu = GroupName::try_from("eu").expect("a group name");
    let us = GroupName::try_from("us").expect("a group name");

    assert_eq!(GroupSelection::Any.claimable_from(), None);
    assert_eq!(
        GroupSelection::Targeted(eu.clone()).claimable_from(),
        Some([eu.clone()].as_slice())
    );
    assert_eq!(
        GroupSelection::Preferred(vec![us.clone(), eu.clone()]).claimable_from(),
        Some([us, eu].as_slice())
    );
}

fn snapshot_preferring(labels: &[(&str, &str)], wait_ms: u64) -> policy_snapshot::GroupSelection {
    policy_snapshot::GroupSelection {
        prefer_instance_labels: labels
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        prefer_instance_wait_ms: wait_ms,
        ..policy_snapshot::GroupSelection::default()
    }
}

#[test]
fn a_snapshot_naming_labels_makes_an_instance_preference_with_its_wait() {
    assert_eq!(
        preference_of(&snapshot_preferring(
            &[("zone", "b"), ("tier", "gold")],
            2500
        )),
        Some(InstancePreference {
            labels: BTreeMap::from([
                ("tier".to_owned(), "gold".to_owned()),
                ("zone".to_owned(), "b".to_owned()),
            ]),
            wait: Duration::from_millis(2500),
        })
    );
}

#[test]
fn a_snapshot_naming_no_labels_or_no_wait_makes_no_preference() {
    assert_eq!(preference_of(&snapshot_preferring(&[], 2500)), None);
    assert_eq!(
        preference_of(&snapshot_preferring(&[("zone", "b")], 0)),
        None
    );
}

/// A group with a live registration of the asking node that advertises `local_credits`, and as many in all.
fn local(name: &str, local_credits: u64) -> GroupInfo {
    GroupInfo {
        local_registrations: 1,
        local_credits,
        ..group(name, 1, local_credits)
    }
}

/// What the selection takes for each draw below the bound it asked, and the bound it asked.
fn drawn_weighted(
    members: &[GroupInfo],
    limits: &GroupLimits,
    weight: LocalityWeight,
) -> (usize, Vec<Option<String>>) {
    let asked = Mutex::new(Vec::new());
    let probe = |bound: NonZeroUsize| {
        asked.lock().unwrap().push(bound.get());
        0
    };
    let _ignored =
        GroupSelection::Any.select_weighted(members, limits, &GroupDraw { below: &probe }, weight);
    let bound = asked.lock().unwrap().first().copied().unwrap_or(0);
    let by_draw = (0..bound)
        .map(|index| {
            let draw = move |_bound: NonZeroUsize| index;
            GroupSelection::Any
                .select_weighted(members, limits, &GroupDraw { below: &draw }, weight)
                .map(|info| info.group.to_string())
        })
        .collect();
    (bound, by_draw)
}

#[test]
fn a_weight_of_zero_asks_the_draw_what_select_asks_it_and_takes_what_select_takes() {
    let members = [
        local("a", 2),
        group("b", 1, 3),
        local("c", 1),
        group("d", 1, 0),
    ];
    let asked_by_select = Mutex::new(Vec::new());
    let probe = |bound: NonZeroUsize| {
        asked_by_select.lock().unwrap().push(bound.get());
        0
    };
    let _ignored = GroupSelection::Any.select(
        &members,
        &GroupLimits::default(),
        &GroupDraw { below: &probe },
    );

    let (bound, weighted) = drawn_weighted(&members, &GroupLimits::default(), LocalityWeight::OFF);

    assert_eq!(vec![bound], *asked_by_select.lock().unwrap());
    let plain: Vec<Option<String>> = (0..bound)
        .map(|index| selected(&GroupSelection::Any, &members, index))
        .collect();
    assert_eq!(weighted, plain);
}

#[test]
fn a_weight_adds_that_many_shares_to_each_candidate_with_local_credits() {
    let members = [local("a", 2), group("b", 1, 3), local("c", 1)];

    let (bound, by_draw) =
        drawn_weighted(&members, &GroupLimits::default(), LocalityWeight::new(2));

    let named = |name: &str| Some(name.to_owned());
    assert_eq!(bound, 3 + 2 * 2);
    assert_eq!(
        by_draw,
        vec![
            named("a"),
            named("b"),
            named("c"),
            named("a"),
            named("c"),
            named("a"),
            named("c")
        ],
        "each candidate once, then the local ones in turn, the weight times each"
    );
}

#[test]
fn a_weight_with_no_local_credit_among_the_candidates_changes_nothing() {
    let members = [group("a", 1, 2), group("b", 1, 3)];
    let registered_here_without_credit = GroupInfo {
        local_registrations: 1,
        ..group("c", 1, 1)
    };

    let (bound, _) = drawn_weighted(
        &[members.to_vec(), vec![registered_here_without_credit]].concat(),
        &GroupLimits::default(),
        LocalityWeight::new(5),
    );

    assert_eq!(
        bound, 3,
        "a registration here with no credit of its own earns no share"
    );
}

#[test]
fn a_weight_is_never_above_the_eligibility_of_a_group() {
    let at_its_limit = GroupInfo {
        running_attempts: 2,
        ..local("a", 4)
    };
    let members = [at_its_limit, group("b", 1, 3)];

    let (bound, by_draw) = drawn_weighted(&members, &limits(Some(2), &[]), LocalityWeight::new(9));

    assert_eq!(
        (bound, by_draw),
        (1, vec![Some("b".to_owned())]),
        "the local group is out of the tier of groups with room, so it has no share and cannot be selected"
    );
}

#[test]
fn a_weight_never_selects_for_preferred_or_targeted_calls() {
    let members = [group("a", 1, 2), local("b", 3)];
    let draw = |_bound: NonZeroUsize| 5;

    let preferred_choice = preferred(&["a", "b"])
        .select_weighted(
            &members,
            &GroupLimits::default(),
            &GroupDraw { below: &draw },
            LocalityWeight::new(4),
        )
        .map(|info| info.group.to_string());
    let targeted_choice = targeted("a")
        .select_weighted(
            &members,
            &GroupLimits::default(),
            &GroupDraw { below: &draw },
            LocalityWeight::new(4),
        )
        .map(|info| info.group.to_string());

    assert_eq!(
        (preferred_choice, targeted_choice),
        (Some("a".to_owned()), Some("a".to_owned()))
    );
}
