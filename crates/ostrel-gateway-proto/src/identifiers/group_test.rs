use proptest::prelude::*;

use super::*;

fn group(text: &str) -> Result<GroupName, GroupNameError> {
    text.parse()
}

#[test]
fn group_name_accepts_one_character() {
    assert_eq!(group("a").unwrap().as_str(), "a");
}

#[test]
fn group_name_accepts_leading_digit() {
    assert_eq!(group("7eu").unwrap().as_str(), "7eu");
}

#[test]
fn group_name_accepts_dots_hyphens_and_underscores_after_first_character() {
    assert_eq!(group("eu-west.blue_1").unwrap().as_str(), "eu-west.blue_1");
}

#[test]
fn group_name_accepts_sixty_three_characters() {
    let longest = "a".repeat(63);

    assert_eq!(group(&longest).unwrap().as_str(), longest);
}

#[test]
fn group_name_rejects_sixty_four_characters() {
    assert_eq!(
        group(&"a".repeat(64)),
        Err(GroupNameError::TooLong { length: 64 })
    );
}

#[test]
fn group_name_rejects_empty() {
    assert_eq!(group(""), Err(GroupNameError::Empty));
}

#[test]
fn group_name_rejects_leading_dot() {
    assert_eq!(
        group(".eu"),
        Err(GroupNameError::InvalidFirstCharacter { character: '.' })
    );
}

#[test]
fn group_name_rejects_leading_hyphen() {
    assert_eq!(
        group("-eu"),
        Err(GroupNameError::InvalidFirstCharacter { character: '-' })
    );
}

#[test]
fn group_name_rejects_leading_underscore() {
    assert_eq!(
        group("_eu"),
        Err(GroupNameError::InvalidFirstCharacter { character: '_' })
    );
}

#[test]
fn group_name_rejects_uppercase_first_character() {
    assert_eq!(
        group("Eu"),
        Err(GroupNameError::InvalidFirstCharacter { character: 'E' })
    );
}

#[test]
fn group_name_rejects_uppercase_later_character() {
    assert_eq!(
        group("eU"),
        Err(GroupNameError::InvalidCharacter {
            character: 'U',
            position: 1
        })
    );
}

#[test]
fn group_name_rejects_whitespace() {
    assert_eq!(
        group("eu west"),
        Err(GroupNameError::InvalidCharacter {
            character: ' ',
            position: 2
        })
    );
}

#[test]
fn group_name_rejects_leading_whitespace() {
    assert_eq!(
        group(" eu"),
        Err(GroupNameError::InvalidFirstCharacter { character: ' ' })
    );
}

#[test]
fn group_name_rejects_unassigned_queue_wildcard() {
    assert_eq!(
        group("*"),
        Err(GroupNameError::InvalidFirstCharacter { character: '*' })
    );
}

#[test]
fn group_name_rejects_non_ascii_character() {
    assert_eq!(
        group("eü"),
        Err(GroupNameError::InvalidCharacter {
            character: 'ü',
            position: 1
        })
    );
}

#[test]
fn group_name_counts_length_in_bytes() {
    let sixty_two_then_two_byte_character = format!("{}é", "a".repeat(62));

    assert_eq!(
        group(&sixty_two_then_two_byte_character),
        Err(GroupNameError::TooLong { length: 64 })
    );
}

#[test]
fn group_name_try_from_str_matches_parse() {
    assert_eq!(GroupName::try_from("eu"), group("eu"));
}

#[test]
fn unicast_branch_is_the_empty_string() {
    assert_eq!("".parse::<Branch>(), Ok(Branch::Unicast));
    assert_eq!(Branch::Unicast.to_string(), "");
}

#[test]
fn broadcast_branch_is_its_group_name() {
    let branch = "eu-west".parse::<Branch>().unwrap();

    assert_eq!(branch, Branch::Group(group("eu-west").unwrap()));
    assert_eq!(branch.to_string(), "eu-west");
}

#[test]
fn branch_rejects_invalid_group_name() {
    assert_eq!(
        "EU".parse::<Branch>(),
        Err(GroupNameError::InvalidFirstCharacter { character: 'E' })
    );
}

#[test]
fn branch_rejects_whitespace_only() {
    assert_eq!(
        " ".parse::<Branch>(),
        Err(GroupNameError::InvalidFirstCharacter { character: ' ' })
    );
}

const GROUP_NAME: &str = "[a-z0-9][a-z0-9._-]{0,62}";

proptest! {
    #[test]
    fn group_name_display_of_parse_is_identity(text in GROUP_NAME) {
        prop_assert_eq!(group(&text).map(|group| group.to_string()), Ok(text));
    }

    #[test]
    fn group_name_parse_of_display_is_identity(text in GROUP_NAME) {
        let parsed = group(&text).unwrap();

        prop_assert_eq!(group(&parsed.to_string()), Ok(parsed));
    }

    #[test]
    fn group_name_rejects_any_uppercase_letter(prefix in "[a-z0-9]{1,30}", upper in "[A-Z]", suffix in "[a-z0-9]{0,30}") {
        let text = format!("{prefix}{upper}{suffix}");

        let rejected_as_invalid_character = matches!(group(&text), Err(GroupNameError::InvalidCharacter { .. }));

        prop_assert!(rejected_as_invalid_character);
    }

    #[test]
    fn branch_parse_of_display_is_identity(text in prop_oneof![Just(String::new()), GROUP_NAME.prop_map(String::from)]) {
        let parsed = text.parse::<Branch>().unwrap();

        prop_assert_eq!(parsed.to_string().parse::<Branch>(), Ok(parsed));
    }
}
