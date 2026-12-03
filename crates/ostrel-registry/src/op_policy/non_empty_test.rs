use super::*;

#[test]
fn empty_list_is_rejected() {
    assert_eq!(NonEmpty::<u8>::new(Vec::new()), None);
}

#[test]
fn entries_keep_their_order() {
    let list = NonEmpty::new(vec![3, 1, 2]).expect("list has entries");

    assert_eq!(list.as_slice(), [3, 1, 2]);
}

#[test]
fn concatenation_keeps_the_earlier_list_first() {
    let earlier = NonEmpty::new(vec![1, 2]).expect("list has entries");
    let later = NonEmpty::new(vec![3]).expect("list has entries");

    assert_eq!(earlier.concat(later).as_slice(), [1, 2, 3]);
}

#[test]
fn entries_display_separated_by_semicolons() {
    let list = NonEmpty::new(vec!["first", "second", "third"]).expect("list has entries");

    assert_eq!(list.to_string(), "first; second; third");
}

#[test]
fn single_entry_displays_alone() {
    let list = NonEmpty::new(vec!["only"]).expect("list has entries");

    assert_eq!(list.to_string(), "only");
}
