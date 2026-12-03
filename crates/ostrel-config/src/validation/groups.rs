use super::Report;
use crate::GroupsConfig;

pub(super) fn check(groups: &GroupsConfig, report: &mut Report) {
    for (index, group_override) in groups.overrides.iter().enumerate() {
        let key = format!("groups.overrides[{index}]");
        report.non_empty_list(format!("{key}.ops"), &group_override.ops);
        report.positive(
            format!("{key}.group_max_in_flight"),
            group_override.group_max_in_flight,
        );
    }
}

#[cfg(test)]
#[path = "groups_test.rs"]
mod groups_test;
