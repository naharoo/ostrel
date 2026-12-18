use std::cell::Cell;

use ostrel_config::CelExpression;
use prost_reflect::prost::Message as _;
use prost_reflect::prost_types::FileDescriptorSet;
use prost_reflect::{DescriptorPool, MessageDescriptor};

use super::super::test_support::compiler;
use super::*;
use crate::cel::test_support::{order, scalars};

fn expression(source: &str) -> CelExpression {
    CelExpression::new(source)
}

/// The compiler the cache is told to call, counting its compiles.
struct Compiles {
    count: Cell<usize>,
}

impl Compiles {
    fn new() -> Self {
        Self {
            count: Cell::new(0),
        }
    }

    fn rule(
        &self,
        cache: &CallRuleCache,
        source: &str,
        request: &MessageDescriptor,
    ) -> Result<Arc<CallRule>, CompileError> {
        cache.rule(&expression(source), request, || {
            self.count.set(self.count.get() + 1);
            CallRule::compile_contract(&compiler(), &expression(source), request.clone())
        })
    }
}

/// The same message of the same schema, from a pool of its own, as another revision of the contract has.
fn in_another_revision(descriptor: &MessageDescriptor) -> MessageDescriptor {
    let set = FileDescriptorSet {
        file: descriptor
            .parent_pool()
            .file_descriptor_protos()
            .cloned()
            .collect(),
    };
    DescriptorPool::decode(set.encode_to_vec().as_slice())
        .unwrap()
        .get_message_by_name(descriptor.full_name())
        .unwrap()
}

#[test]
fn a_rule_met_again_for_the_same_request_type_is_compiled_once() {
    let (cache, compiles) = (CallRuleCache::default(), Compiles::new());

    let first = compiles.rule(&cache, "true", &order()).unwrap();
    let second = compiles.rule(&cache, "true", &order()).unwrap();

    assert_eq!(
        (compiles.count.get(), Arc::ptr_eq(&first, &second)),
        (1, true)
    );
}

#[test]
fn another_revision_of_the_request_type_compiles_the_rule_anew() {
    let (cache, compiles) = (CallRuleCache::default(), Compiles::new());
    let next_revision = in_another_revision(&order());

    compiles.rule(&cache, "true", &order()).unwrap();
    compiles.rule(&cache, "true", &next_revision).unwrap();
    compiles.rule(&cache, "true", &next_revision).unwrap();

    assert_eq!(compiles.count.get(), 2);
}

#[test]
fn a_rule_of_another_request_type_is_not_shared() {
    let (cache, compiles) = (CallRuleCache::default(), Compiles::new());

    let of_order = compiles.rule(&cache, "true", &order()).unwrap();
    let of_scalars = compiles.rule(&cache, "true", &scalars()).unwrap();

    assert_eq!(
        (compiles.count.get(), Arc::ptr_eq(&of_order, &of_scalars)),
        (2, false)
    );
}

#[test]
fn another_text_for_the_same_request_type_is_not_shared() {
    let (cache, compiles) = (CallRuleCache::default(), Compiles::new());

    compiles.rule(&cache, "true", &order()).unwrap();
    let other = compiles.rule(&cache, "false", &order()).unwrap();

    assert_eq!((compiles.count.get(), other.source()), (2, "false"));
}

#[test]
fn a_rule_that_does_not_compile_is_refused_every_time_and_never_kept() {
    let (cache, compiles) = (CallRuleCache::default(), Compiles::new());

    let first = compiles
        .rule(&cache, "request.id ==", &order())
        .unwrap_err();
    let second = compiles
        .rule(&cache, "request.id ==", &order())
        .unwrap_err();

    assert_eq!((compiles.count.get(), first), (2, second));
}

#[test]
fn a_rule_beyond_the_bound_takes_the_room_of_the_rules_nothing_used_and_is_kept() {
    let (cache, compiles) = (CallRuleCache::with_capacity(2), Compiles::new());
    compiles.rule(&cache, "true", &order()).unwrap();
    compiles.rule(&cache, "false", &order()).unwrap();

    compiles.rule(&cache, "1 == 1", &order()).unwrap();
    compiles.rule(&cache, "1 == 1", &order()).unwrap();
    assert_eq!(
        compiles.count.get(),
        3,
        "the third rule is compiled once and kept"
    );
    compiles.rule(&cache, "true", &order()).unwrap();

    assert_eq!(
        compiles.count.get(),
        4,
        "the rule nothing used was dropped for it"
    );
    assert!(cache.kept().len <= 2);
}

#[test]
fn a_cache_whose_rules_were_all_used_drops_them_all_to_make_room() {
    let (cache, compiles) = (CallRuleCache::with_capacity(2), Compiles::new());
    for source in ["true", "false", "true", "false"] {
        compiles.rule(&cache, source, &order()).unwrap();
    }
    assert_eq!(compiles.count.get(), 2);

    compiles.rule(&cache, "1 == 1", &order()).unwrap();
    compiles.rule(&cache, "1 == 1", &order()).unwrap();
    compiles.rule(&cache, "true", &order()).unwrap();

    assert_eq!(
        compiles.count.get(),
        4,
        "the new rule was kept and the two used ones were dropped to make room for it"
    );
}

#[test]
fn a_rule_a_call_holds_survives_the_cache_being_full() {
    let (cache, compiles) = (CallRuleCache::with_capacity(1), Compiles::new());
    let held = compiles.rule(&cache, "true", &order()).unwrap();
    compiles.rule(&cache, "false", &order()).unwrap();

    assert_eq!(held.source(), "true");
}

#[test]
fn a_node_that_keeps_receiving_revisions_keeps_caching_and_lets_the_old_ones_go() {
    let (cache, compiles) = (CallRuleCache::with_capacity(4), Compiles::new());
    let first = compiles
        .rule(&cache, "true", &in_another_revision(&order()))
        .unwrap();
    let first_rule = Arc::downgrade(&first);
    drop(first);
    let mut latest = order();
    for _ in 0..12 {
        latest = in_another_revision(&order());
        compiles.rule(&cache, "true", &latest).unwrap();
    }
    let compiles_so_far = compiles.count.get();

    compiles.rule(&cache, "true", &latest).unwrap();

    assert_eq!(
        compiles.count.get(),
        compiles_so_far,
        "the newest revision is served from the cache however many came before it"
    );
    assert!(
        first_rule.upgrade().is_none(),
        "the rule of the first revision, which holds its pool, is no longer kept"
    );
    assert!(
        cache.kept().len <= 4,
        "the cache keeps no more than its bound"
    );
}

#[test]
fn a_rule_used_since_the_cache_last_made_room_stays_when_the_unused_are_dropped() {
    let (cache, compiles) = (CallRuleCache::with_capacity(2), Compiles::new());
    let used = in_another_revision(&order());
    let unused = in_another_revision(&order());
    let newest = in_another_revision(&order());
    compiles.rule(&cache, "true", &used).unwrap();
    compiles.rule(&cache, "true", &unused).unwrap();
    compiles.rule(&cache, "true", &used).unwrap();
    compiles.rule(&cache, "true", &newest).unwrap();
    assert_eq!(compiles.count.get(), 3);

    compiles.rule(&cache, "true", &used).unwrap();
    compiles.rule(&cache, "true", &newest).unwrap();
    assert_eq!(
        compiles.count.get(),
        3,
        "the rule that was used and the newest one are kept"
    );
    compiles.rule(&cache, "true", &unused).unwrap();

    assert_eq!(
        compiles.count.get(),
        4,
        "the rule nothing used was dropped to make room"
    );
}

const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

#[test]
fn two_callers_that_miss_together_keep_one_rule_and_both_evaluate_it() {
    let cache = ProgramCache::<u32>::default();
    let request = order();
    let source = expression("true");
    let (entered, compiling) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let (cache, source, request) = (&cache, &source, &request);

    let (slow, quick) = std::thread::scope(|scope| {
        let slow = scope.spawn(move || {
            cache.rule(source, request, || {
                entered.send(()).expect("the test is waiting");
                released
                    .recv_timeout(FAILURE_BOUND)
                    .expect("the other caller finished while this one compiled");
                Ok(1)
            })
        });
        compiling
            .recv_timeout(FAILURE_BOUND)
            .expect("the first caller is compiling");
        let quick = cache.rule(source, request, || Ok(2)).unwrap();
        release.send(()).expect("the first caller waits");
        (slow.join().unwrap().unwrap(), quick)
    });

    assert_eq!((*slow, *quick), (2, 2), "both evaluate the rule kept first");
    assert!(Arc::ptr_eq(&slow, &quick));
    assert_eq!(cache.kept().len, 1);
}
