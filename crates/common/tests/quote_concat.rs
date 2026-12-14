//! Tests of the persistent list used for concatenated code fragments.

use std::hash::{Hash, Hasher};

use fe_common::persistent_list::{Debit, ListTooLong, PersistentList, StepMeter};
use rustc_hash::FxHasher;

fn list(values: impl IntoIterator<Item = u32>) -> PersistentList<u32> {
    values.into_iter().collect()
}

fn items(list: &PersistentList<u32>) -> Vec<u32> {
    list.iter().copied().collect()
}

/// A debit from a meter that one concatenation cannot exhaust: these tests
/// exercise the list, not the budget.
fn paid() -> Debit {
    StepMeter::new(&mut 0, usize::MAX)
        .charge(usize::MAX)
        .unwrap()
}

#[test]
fn concatenation_keeps_operands_and_order() {
    let a = list([1, 2, 3]);
    let b = list([4, 5]);
    let both = a.concat(&b, paid()).unwrap();
    assert_eq!(items(&both), [1, 2, 3, 4, 5]);
    assert_eq!(items(&a), [1, 2, 3]);
    assert_eq!(items(&b), [4, 5]);
    assert_eq!(both.len(), 5);
    assert_eq!(both.iter().len(), 5);
    let empty = PersistentList::<u32>::new();
    assert!(a.concat(&empty, paid()).unwrap().ptr_eq(&a));
    assert!(empty.concat(&b, paid()).unwrap().ptr_eq(&b));
    assert!(empty.concat(&empty, paid()).unwrap().is_empty());
}

#[test]
fn association_does_not_change_the_elements() {
    let [a, b, c] = [1, 2, 3].map(PersistentList::singleton);
    let left = a.concat(&b, paid()).unwrap().concat(&c, paid()).unwrap();
    let right = a.concat(&b.concat(&c, paid()).unwrap(), paid()).unwrap();
    assert_eq!(items(&left), items(&right));
}

#[test]
fn a_doubled_list_counts_occurrences_without_expanding() {
    let mut xs = PersistentList::singleton(7u32);
    for _ in 0..62 {
        xs = xs.concat(&xs, paid()).unwrap();
    }
    assert_eq!(xs.len(), 1usize << 62);
    assert_eq!(xs.iter().len(), 1usize << 62);
    assert_eq!(xs.iter().take(3).copied().collect::<Vec<_>>(), [7, 7, 7]);
    assert_eq!(xs.iter_distinct().count(), 1);
    let doubled = xs.concat(&xs, paid()).unwrap();
    assert_eq!(doubled.len(), 1usize << 63);
    // The next doubling does not fit in a `usize`.
    assert_eq!(doubled.concat(&doubled, paid()), Err(ListTooLong));
    let mut calls = 0;
    let mapped = doubled
        .try_map(|n| {
            calls += 1;
            Ok::<_, ()>(u64::from(*n))
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(mapped.len(), doubled.len());
}

#[test]
fn a_very_deep_chain_is_traversed_compared_hashed_and_dropped_iteratively() {
    const DEPTH: u32 = 300_000;
    let build = || {
        let mut chain = PersistentList::<u32>::new();
        for n in 0..DEPTH {
            chain = chain.concat(&PersistentList::singleton(n), paid()).unwrap();
        }
        chain
    };
    let (a, b) = (build(), build());
    assert_eq!(a.len(), DEPTH as usize);
    assert_eq!(a.iter().copied().last(), Some(DEPTH - 1));
    assert_eq!(a.iter_distinct().count(), DEPTH as usize);
    assert!(a == b);
    let digest = |list: &PersistentList<u32>| {
        let mut hasher = FxHasher::default();
        list.hash(&mut hasher);
        hasher.finish()
    };
    assert_eq!(digest(&a), digest(&b));
    let mapped = a.try_map(|n| Ok::<_, ()>(u64::from(*n) + 1)).unwrap();
    assert_eq!(mapped.iter().copied().last(), Some(u64::from(DEPTH)));
    let right = (0..DEPTH).rev().fold(PersistentList::new(), |tail, n| {
        PersistentList::singleton(n).concat(&tail, paid()).unwrap()
    });
    assert_eq!(items(&right), items(&a));
    drop(a);
    drop(b);
    drop(mapped);
    drop(right);
}

#[test]
fn equality_compares_shared_subtrees_once() {
    let build = || {
        let mut xs = PersistentList::singleton(1u32);
        for _ in 0..60 {
            xs = xs.concat(&xs, paid()).unwrap();
        }
        xs
    };
    let (a, b) = (build(), build());
    assert!(!a.ptr_eq(&b));
    assert!(a == b);
    let longer = a.concat(&PersistentList::singleton(1), paid()).unwrap();
    assert!(a != longer);
    let other = {
        let mut xs = PersistentList::singleton(2u32);
        for _ in 0..60 {
            xs = xs.concat(&xs, paid()).unwrap();
        }
        xs
    };
    assert!(a != other);
}

#[test]
fn debug_output_is_bounded() {
    let mut xs = PersistentList::singleton(1u32);
    for _ in 0..40 {
        xs = xs.concat(&xs, paid()).unwrap();
    }
    let text = format!("{xs:?}");
    assert!(text.len() < 200, "{text}");
    assert!(text.contains("len 1099511627776"));
}

#[test]
fn try_map_stops_at_the_first_error() {
    let xs = list([1, 2, 3, 4]);
    let mut seen = Vec::new();
    let result = xs.try_map(|n| {
        seen.push(*n);
        if *n == 3 { Err(*n) } else { Ok(*n) }
    });
    assert_eq!(result.err(), Some(3));
    assert_eq!(seen, [1, 2, 3]);
}
