use super::Report;
use crate::GroupsConfig;

pub(super) fn check(groups: &GroupsConfig, report: &mut Report) {
    for (index, group_override) in groups.overrides.iter().enumerate() {
        let key = format!("groups.overrides[{index}]");
        report.op_globs(&format!("{key}.ops"), &group_override.ops);
        report.non_empty(format!("{key}.group"), &group_override.group);
        report.positive(
            format!("{key}.group_max_in_flight"),
            group_override.group_max_in_flight,
        );
    }
}

#[cfg(test)]
#[path = "groups_test.rs"]
mod groups_test;
