use std::num::NonZeroU32;

use ostrel_gateway_proto::identifiers::OpId;

use super::{CALLS_SCANNED_PER_PAGE, scan_of_op};

fn create() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

#[test]
fn the_look_for_calls_of_an_op_reads_pages_of_the_bound_of_the_calls_of_the_op_and_no_other_filter()
{
    let (filter, page) = scan_of_op(&create(), None);

    assert_eq!(filter.op, Some(create()));
    assert_eq!(
        filter.state, None,
        "a state filter reads and sorts every call in flight of the shard"
    );
    assert_eq!(page.limit, NonZeroU32::new(CALLS_SCANNED_PER_PAGE).unwrap());
    assert_eq!(page.after, None);
}
