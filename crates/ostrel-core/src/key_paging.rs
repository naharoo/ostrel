//! Paging a list the Backend returns whole, by the key of its entries.

use ostrel_backend::types::{Cursor, Page, Paged};

#[cfg(test)]
#[path = "key_paging_test.rs"]
mod key_paging_test;
