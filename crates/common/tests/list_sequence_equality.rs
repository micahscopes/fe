//! Laws of equality and hashing for `PersistentList`: they follow the sequence
//! of elements, never the grouping of the concatenations that built it.

use std::hash::{Hash, Hasher};

use fe_common::persistent_list::PersistentList;
use rustc_hash::FxHasher;

/// An element with an identity (what it says) and an origin (where it was
/// written), standing for a code fragment: two elements are the same only when
/// both agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Part {
    text: u32,
    origin: u32,
}

type List = PersistentList<Part>;

fn part(text: u32, origin: u32) -> Part {
    Part { text, origin }
}

fn parts(count: u32) -> Vec<Part> {
    (0..count).map(|n| part(n, 1000 + n)).collect()
}

fn digest(list: &List) -> u64 {
    let mut hasher = FxHasher::default();
    list.hash(&mut hasher);
    hasher.finish()
}

fn one(part: Part) -> List {
    PersistentList::singleton(part)
}

fn left_fold(items: &[Part]) -> List {
    items.iter().fold(PersistentList::new(), |list, item| {
        list.concat(&one(*item)).unwrap()
    })
}

fn right_fold(items: &[Part]) -> List {
    items
        .iter()
        .rev()
        .fold(PersistentList::new(), |list, item| {
            one(*item).concat(&list).unwrap()
        })
}

fn balanced_fold(items: &[Part]) -> List {
    match items {
        [] => PersistentList::new(),
        [only] => one(*only),
        _ => {
            let (front, back) = items.split_at(items.len() / 2);
            balanced_fold(front).concat(&balanced_fold(back)).unwrap()
        }
    }
}

/// `element` doubled `times` times: `2^times` occurrences held in `times + 1`
/// nodes. Every call builds its own nodes.
fn doubled(element: Part, times: u32) -> List {
    let mut list = one(element);
    for _ in 0..times {
        list = list.concat(&list).unwrap();
    }
    list
}

fn assert_same_value(a: &List, b: &List) {
    assert!(a == b, "the lists must be equal");
    assert!(b == a, "equality must be symmetric");
    assert_eq!(digest(a), digest(b), "equal lists must hash alike");
}

fn assert_different_value(a: &List, b: &List) {
    assert!(a != b, "the lists must differ");
    assert!(b != a, "inequality must be symmetric");
}

#[test]
fn left_right_and_balanced_folds_of_the_same_elements_are_one_value() {
    for count in [1, 2, 3, 5, 16, 100, 128] {
        let items = parts(count);
        let (left, right, balanced) =
            (left_fold(&items), right_fold(&items), balanced_fold(&items));
        let collected: List = items.iter().copied().collect();
        assert_same_value(&left, &right);
        assert_same_value(&left, &balanced);
        assert_same_value(&right, &balanced);
        assert_same_value(&left, &collected);
        // The order of the elements is the same too.
        let seen: Vec<Part> = right.iter().copied().collect();
        assert_eq!(seen, items);
    }
}

#[test]
fn every_grouping_of_four_elements_is_one_value() {
    let [a, b, c, d] = [0, 1, 2, 3].map(|n| one(part(n, n)));
    let cat = |x: &List, y: &List| x.concat(y).unwrap();
    let groupings = [
        cat(&cat(&cat(&a, &b), &c), &d),
        cat(&cat(&a, &cat(&b, &c)), &d),
        cat(&cat(&a, &b), &cat(&c, &d)),
        cat(&a, &cat(&cat(&b, &c), &d)),
        cat(&a, &cat(&b, &cat(&c, &d))),
    ];
    for other in &groupings[1..] {
        assert_same_value(&groupings[0], other);
    }
}

#[test]
fn the_empty_list_on_either_side_changes_neither_equality_nor_hash() {
    let empty = List::new();
    let items = parts(40);
    for list in [left_fold(&items), right_fold(&items), balanced_fold(&items)] {
        let before = empty.concat(&list).unwrap();
        let after = list.concat(&empty).unwrap();
        let both = empty.concat(&list.concat(&empty).unwrap()).unwrap();
        for other in [&before, &after, &both] {
            assert_same_value(&list, other);
            assert_same_value(&left_fold(&items), other);
        }
    }
    let nothing = empty.concat(&empty).unwrap();
    assert_same_value(&nothing, &empty);
    assert_same_value(&nothing, &left_fold(&[]));
    assert_different_value(&empty, &one(part(0, 0)));
    assert_different_value(&one(part(0, 0)), &empty);
}

#[test]
fn a_different_order_is_a_different_value_in_every_grouping() {
    let items = parts(32);
    let mut swapped = items.clone();
    swapped.swap(10, 11);
    let mut rotated = items.clone();
    rotated.rotate_left(1);
    for other in [&swapped, &rotated] {
        let reference = left_fold(&items);
        for list in [left_fold(other), right_fold(other), balanced_fold(other)] {
            assert_different_value(&reference, &list);
            assert_ne!(digest(&reference), digest(&list));
        }
    }
    let reversed: Vec<Part> = items.iter().rev().copied().collect();
    assert_different_value(&left_fold(&items), &right_fold(&reversed));
}

#[test]
fn a_different_origin_is_a_different_value_in_every_grouping() {
    // The same texts written at other places: only the origin differs.
    let items = parts(32);
    let moved: Vec<Part> = items.iter().map(|p| part(p.text, p.origin + 1)).collect();
    let mut one_moved = items.clone();
    one_moved[17].origin += 1;
    for other in [&moved, &one_moved] {
        for list in [left_fold(other), right_fold(other), balanced_fold(other)] {
            for reference in [left_fold(&items), right_fold(&items), balanced_fold(&items)] {
                assert_different_value(&reference, &list);
                assert_ne!(digest(&reference), digest(&list));
            }
        }
    }
    // The same text and origin in the same places is one value.
    assert_same_value(&left_fold(&moved), &balanced_fold(&moved));
}

#[test]
fn a_longer_list_and_an_unequal_tail_are_different_values() {
    let items = parts(64);
    let longer = left_fold(&items).concat(&one(part(64, 1064))).unwrap();
    assert_different_value(&left_fold(&items), &longer);
    assert_different_value(&balanced_fold(&items), &longer);
    let mut other_tail = items.clone();
    other_tail[63] = part(63, 9999);
    assert_different_value(&left_fold(&items), &right_fold(&other_tail));
    let mut other_head = items.clone();
    other_head[0] = part(0, 9999);
    assert_different_value(&balanced_fold(&items), &left_fold(&other_head));
}

#[test]
fn identical_shared_lists_are_equal_without_any_comparison() {
    let list = balanced_fold(&parts(1000));
    let (equal, work) = list.equal_counting_work(&list.clone());
    assert!(equal);
    assert_eq!(work, 0);
}

#[test]
fn folds_of_128_elements_compare_in_work_proportional_to_the_length() {
    let items = parts(128);
    let (left, right, balanced) = (left_fold(&items), right_fold(&items), balanced_fold(&items));
    for (a, b) in [(&left, &right), (&left, &balanced), (&right, &balanced)] {
        let (equal, work) = a.equal_counting_work(b);
        assert!(equal);
        assert!(work <= 16 * 128, "{work} steps for 128 elements");
    }
}

#[test]
fn doubled_lists_built_separately_and_grouped_differently_are_one_value() {
    let x = part(7, 70);
    // 2^62 occurrences: expanded, any of these would not fit in memory.
    let whole = doubled(x, 62);
    assert_eq!(whole.len(), 1usize << 62);
    let groupings = [
        doubled(x, 62),
        doubled(x, 61).concat(&doubled(x, 61)).unwrap(),
        doubled(x, 61)
            .concat(&doubled(x, 60))
            .unwrap()
            .concat(&doubled(x, 60))
            .unwrap(),
        doubled(x, 60)
            .concat(&doubled(x, 60).concat(&doubled(x, 61)).unwrap())
            .unwrap(),
        // The binary expansion of 2^62: pieces of 2^61, 2^60, .. 2^0 and one
        // more single element.
        (0..=61)
            .rev()
            .fold(PersistentList::new(), |list, times| {
                list.concat(&doubled(x, times)).unwrap()
            })
            .concat(&one(x))
            .unwrap(),
    ];
    for (index, other) in groupings.iter().enumerate() {
        let (equal, work) = whole.equal_counting_work(other);
        assert!(equal, "grouping {index}");
        assert!(work <= 50_000, "grouping {index}: {work} steps");
        assert_same_value(&whole, other);
        // Each grouping was also built from fresh nodes.
        assert_eq!(other.len(), whole.len(), "grouping {index}");
    }
}

#[test]
fn a_repeated_element_shifted_by_one_is_compared_without_expansion() {
    let x = part(7, 70);
    for times in [10, 40, 61] {
        let front = one(x).concat(&doubled(x, times)).unwrap();
        let back = doubled(x, times).concat(&one(x)).unwrap();
        let (equal, work) = front.equal_counting_work(&back);
        assert!(equal, "{times} doublings");
        assert!(work <= 50_000, "{times} doublings: {work} steps");
        assert_same_value(&front, &back);
    }
}

#[test]
fn compressed_lists_with_an_unequal_tail_or_origin_differ_in_bounded_work() {
    let x = part(7, 70);
    let y = part(7, 71);
    let base = doubled(x, 62);
    let with_x = base.concat(&one(x)).unwrap();
    let with_y = base.concat(&one(y)).unwrap();
    let front_y = one(y).concat(&base).unwrap();
    for (a, b) in [
        (&with_x, &with_y),
        (&with_y, &with_x),
        (&with_x, &front_y),
        (&base, &with_x),
    ] {
        let (equal, work) = a.equal_counting_work(b);
        assert!(!equal);
        assert!(work <= 50_000, "{work} steps");
        assert_different_value(a, b);
    }
    // The same list with one element somewhere in the middle changed. The
    // lists are built from different nodes, so the digests decide.
    let middle_a = doubled(x, 50)
        .concat(&one(x))
        .unwrap()
        .concat(&doubled(x, 50))
        .unwrap();
    let middle_b = doubled(x, 50)
        .concat(&one(y))
        .unwrap()
        .concat(&doubled(x, 50))
        .unwrap();
    let (equal, work) = middle_a.equal_counting_work(&middle_b);
    assert!(!equal);
    assert!(work <= 50_000, "{work} steps");
    assert_different_value(&middle_a, &middle_b);
}

#[test]
fn a_deep_spine_equals_the_same_elements_grouped_the_other_way() {
    const DEPTH: u32 = 300_000;
    let items = parts(DEPTH);
    let (left, right) = (left_fold(&items), right_fold(&items));
    let (equal, work) = left.equal_counting_work(&right);
    assert!(equal);
    assert!(
        work <= 16 * DEPTH as usize,
        "{work} steps for {DEPTH} elements"
    );
    assert_same_value(&left, &right);
    // The same spine built again, and spines with one element changed at
    // the far end and at the front, which the digests tell apart at once.
    assert_same_value(&left, &left_fold(&items));
    let mut changed = items.clone();
    changed[DEPTH as usize - 1].origin += 1;
    let (equal, work) = left.equal_counting_work(&left_fold(&changed));
    assert!(!equal);
    assert!(
        work <= 16 * DEPTH as usize,
        "{work} steps for {DEPTH} elements"
    );
    assert_different_value(&right, &right_fold(&changed));
    let mut first_changed = items;
    first_changed[0].text += 1;
    assert_different_value(&left, &right_fold(&first_changed));
    drop((left, right, changed, first_changed));
}
