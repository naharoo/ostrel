//! A Backend made of several shards, each an independent Backend of its own, behind one `Backend`.

mod claim_start;
mod counts;
mod events;
mod layout_agreement;
mod listing;
mod tagged;
