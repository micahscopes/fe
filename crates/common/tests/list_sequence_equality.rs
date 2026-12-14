//! Laws of equality and hashing for `PersistentList`: they follow the sequence
//! of elements, never the grouping of the concatenations that built it.

use std::hash::{Hash, Hasher};

use fe_common::persistent_list::{BudgetExceeded, Debit, ListTooLong, PersistentList, StepMeter};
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

/// A debit from a meter that one concatenation cannot exhaust. The laws below
/// are about equality and hashing, not about the budget; the budget has its own
/// tests at the end.
fn paid() -> Debit {
    StepMeter::new(&mut 0, usize::MAX)
        .charge(usize::MAX)
        .unwrap()
}

trait Cat: Sized {
    fn cat(&self, other: &Self) -> Result<Self, ListTooLong>;
}

impl<T: Hash> Cat for PersistentList<T> {
    fn cat(&self, other: &Self) -> Result<Self, ListTooLong> {
        self.concat(other, paid())
    }
}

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
        list.cat(&one(*item)).unwrap()
    })
}

fn right_fold(items: &[Part]) -> List {
    items
        .iter()
        .rev()
        .fold(PersistentList::new(), |list, item| {
            one(*item).cat(&list).unwrap()
        })
}

fn balanced_fold(items: &[Part]) -> List {
    match items {
        [] => PersistentList::new(),
        [only] => one(*only),
        _ => {
            let (front, back) = items.split_at(items.len() / 2);
            balanced_fold(front).cat(&balanced_fold(back)).unwrap()
        }
    }
}

/// `element` doubled `times` times: `2^times` occurrences held in `times + 1`
/// nodes. Every call builds its own nodes.
fn doubled(element: Part, times: u32) -> List {
    let mut list = one(element);
    for _ in 0..times {
        list = list.cat(&list).unwrap();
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
    let cat = |x: &List, y: &List| x.cat(y).unwrap();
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
        let before = empty.cat(&list).unwrap();
        let after = list.cat(&empty).unwrap();
        let both = empty.cat(&list.cat(&empty).unwrap()).unwrap();
        for other in [&before, &after, &both] {
            assert_same_value(&list, other);
            assert_same_value(&left_fold(&items), other);
        }
    }
    let nothing = empty.cat(&empty).unwrap();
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
    let longer = left_fold(&items).cat(&one(part(64, 1064))).unwrap();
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
        doubled(x, 61).cat(&doubled(x, 61)).unwrap(),
        doubled(x, 61)
            .cat(&doubled(x, 60))
            .unwrap()
            .cat(&doubled(x, 60))
            .unwrap(),
        doubled(x, 60)
            .cat(&doubled(x, 60).cat(&doubled(x, 61)).unwrap())
            .unwrap(),
        // The binary expansion of 2^62: pieces of 2^61, 2^60, .. 2^0 and one
        // more single element.
        (0..=61)
            .rev()
            .fold(PersistentList::new(), |list, times| {
                list.cat(&doubled(x, times)).unwrap()
            })
            .cat(&one(x))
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
        let front = one(x).cat(&doubled(x, times)).unwrap();
        let back = doubled(x, times).cat(&one(x)).unwrap();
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
    let with_x = base.cat(&one(x)).unwrap();
    let with_y = base.cat(&one(y)).unwrap();
    let front_y = one(y).cat(&base).unwrap();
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
        .cat(&one(x))
        .unwrap()
        .cat(&doubled(x, 50))
        .unwrap();
    let middle_b = doubled(x, 50)
        .cat(&one(y))
        .unwrap()
        .cat(&doubled(x, 50))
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

// The bound of the exact comparison: at most 8n + 1 counted steps for two
// lists of n occurrences, however the two lists are stored.

/// `list` joined to itself `times` times.
fn double_from(list: &List, times: u32) -> List {
    (0..times).fold(list.clone(), |list, _| list.cat(&list).unwrap())
}

/// A block of 16 distinct elements, built balanced. Every call builds its own
/// nodes.
fn block() -> List {
    balanced_fold(&parts(16))
}

#[test]
fn spines_of_one_shared_block_in_opposite_groupings_compare_within_8n_plus_1() {
    // A left spine and a right spine of 2000 copies of one block of 16
    // elements: the offset route alone needs about h^2 / 2 = 2 000 000 tasks
    // for n = 32 000 elements and gives up after 2n.
    const BLOCKS: usize = 2000;
    let (b_left, b_right) = (block(), block());
    let mut left = b_left.clone();
    let mut right = b_right.clone();
    for _ in 1..BLOCKS {
        left = left.cat(&b_left).unwrap();
        right = b_right.cat(&right).unwrap();
    }
    let n = left.len();
    assert_eq!(n, 16 * BLOCKS);
    let (equal, work) = left.equal_counting_work(&right);
    eprintln!("spines of {BLOCKS} blocks, n = {n}: {work} steps");
    assert!(equal);
    assert!(work <= 8 * n + 1, "{work} steps for n = {n}");
    assert_same_value(&left, &right);
    // One element of the last block changed: unequal, and decided at once.
    let mut changed = parts(16);
    changed[15].origin += 1;
    let b_changed = balanced_fold(&changed);
    let other = (2..BLOCKS).fold(b_right.clone(), |tail, _| b_right.cat(&tail).unwrap());
    let other = other.cat(&b_changed).unwrap();
    let (equal, work) = left.equal_counting_work(&other);
    assert!(!equal);
    assert!(work <= 8 * n + 1, "{work} steps for n = {n}");
}

/// The comparison of `m + 1` blocks of `m` equal elements with `m` blocks of
/// `m + 1` equal elements, `m = 2^k`, each stored in `2k + 2` nodes. Both hold
/// `m (m + 1)` copies of the element. `last` is the final element of the second
/// list.
fn coprime_blocks(k: u32, x: Part, last: Part) -> (List, List) {
    let block_m = doubled(x, k);
    let first = double_from(&block_m, k).cat(&block_m).unwrap();
    let block_m1 = doubled(x, k).cat(&one(last)).unwrap();
    let second = double_from(&block_m1, k);
    (first, second)
}

#[test]
fn blocks_of_coprime_lengths_compare_within_8n_plus_1_and_show_the_offset_cost() {
    let x = part(7, 70);
    for k in [3u32, 8, 10] {
        let m = 1usize << k;
        let (first, second) = coprime_blocks(k, x, x);
        let n = m * (m + 1);
        assert_eq!(first.len(), n);
        assert_eq!(second.len(), n);
        let (equal, work) = first.equal_counting_work(&second);
        eprintln!("coprime blocks, k = {k}, n = {n}: {work} steps");
        assert!(equal, "k = {k}");
        assert!(work <= 8 * n + 1, "k = {k}: {work} steps for n = {n}");
        // Every one of the 2m relative positions of a block of one list inside
        // a block of the other is compared: the stored size is 4k + 4 nodes and
        // the work is not bounded by it.
        if k >= 8 {
            assert!(work >= 2 * m, "k = {k}: only {work} steps");
        }
        assert_same_value(&first, &second);
    }
}

// Collision controls. An element whose hash is constant makes every list of one
// length have the same digest, so the digest can no longer tell two lists
// apart. Equality must come from the elements.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Collide(u32);

impl Hash for Collide {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u8(0);
    }
}

fn digest_of<T>(list: &PersistentList<T>) -> u64 {
    let mut hasher = FxHasher::default();
    list.hash(&mut hasher);
    hasher.finish()
}

fn collide_fold(values: &[u32], grouping: u32) -> PersistentList<Collide> {
    let items: Vec<PersistentList<Collide>> = values
        .iter()
        .map(|v| PersistentList::singleton(Collide(*v)))
        .collect();
    match grouping {
        0 => items
            .iter()
            .fold(PersistentList::new(), |list, item| list.cat(item).unwrap()),
        1 => items
            .iter()
            .rev()
            .fold(PersistentList::new(), |list, item| item.cat(&list).unwrap()),
        _ => values.iter().map(|v| Collide(*v)).collect(),
    }
}

#[test]
fn equal_digests_never_prove_equality_in_folds() {
    let values: Vec<u32> = (0..100).collect();
    let mut other = values.clone();
    other[61] += 1000;
    for (a, b) in [(0, 0), (0, 1), (1, 2), (2, 0)] {
        let (first, second) = (collide_fold(&values, a), collide_fold(&other, b));
        assert_eq!(digest_of(&first), digest_of(&second), "the digests collide");
        let (equal, work) = first.equal_counting_work(&second);
        assert!(!equal, "groupings {a} and {b}");
        assert!(work <= 8 * 100 + 1, "{work} steps");
        assert!(first != second);
        // The same elements in another grouping are still equal.
        assert!(first == collide_fold(&values, b));
    }
}

#[test]
fn equal_digests_never_prove_equality_in_compressed_lists() {
    let one_c = |v| PersistentList::singleton(Collide(v));
    let base = (0..62).fold(one_c(1), |list, _| list.cat(&list).unwrap());
    // 2^62 occurrences of one element, and the same with the last one changed,
    // grouped as the binary expansion of 2^62.
    let pieces = (1..=61).rev().fold(PersistentList::new(), |list, times| {
        let piece = (0..times).fold(one_c(1), |p, _| p.cat(&p).unwrap());
        list.cat(&piece).unwrap()
    });
    let same = pieces.cat(&one_c(1)).unwrap().cat(&one_c(1)).unwrap();
    let changed = pieces.cat(&one_c(1)).unwrap().cat(&one_c(2)).unwrap();
    assert_eq!(same.len(), 1usize << 62);
    assert_eq!(digest_of(&base), digest_of(&changed));
    let (equal, work) = base.equal_counting_work(&same);
    assert!(equal);
    assert!(work <= 50_000, "{work} steps");
    let (equal, work) = base.equal_counting_work(&changed);
    assert!(!equal, "the last element differs");
    assert!(work <= 50_000, "{work} steps");
}

#[test]
fn equal_digests_never_prove_equality_in_the_coprime_family() {
    // With a constant hash every pair of these lists has the same digest, so
    // only the elements can tell the changed list apart.
    let k = 8;
    let m = 1usize << k;
    let n = m * (m + 1);
    let one_c = |v| PersistentList::singleton(Collide(v));
    let doubled_c = |v, times: u32| (0..times).fold(one_c(v), |l, _| l.cat(&l).unwrap());
    let block_m = doubled_c(1, k);
    let first = (0..k)
        .fold(block_m.clone(), |l, _| l.cat(&l).unwrap())
        .cat(&block_m)
        .unwrap();
    let build_second = |last| {
        let block = doubled_c(1, k).cat(&one_c(last)).unwrap();
        (0..k).fold(block, |l, _| l.cat(&l).unwrap())
    };
    let (same, changed) = (build_second(1), build_second(2));
    assert_eq!(digest_of(&first), digest_of(&changed));
    let (equal, work) = first.equal_counting_work(&same);
    assert!(equal);
    assert!(work <= 8 * n + 1, "{work} steps");
    // The changed element is the last of every block of the second list.
    let (equal, work) = first.equal_counting_work(&changed);
    assert!(!equal);
    assert!(work <= 8 * n + 1, "{work} steps");
}

// The invariant: a list is never longer than the amount charged for it.

fn charge(used: &mut usize, limit: usize, amount: usize) -> Result<Debit, BudgetExceeded> {
    StepMeter::new(used, limit).charge(amount)
}

#[test]
fn a_meter_refuses_a_charge_past_its_limit_and_leaves_the_counter_unchanged() {
    let mut used = 0;
    assert!(charge(&mut used, 10, 6).is_ok());
    assert_eq!(used, 6);
    // A refused charge adds nothing and gives no debit.
    assert_eq!(charge(&mut used, 10, 5).err(), Some(BudgetExceeded));
    assert_eq!(used, 6);
    assert!(charge(&mut used, 10, 4).is_ok());
    assert_eq!(used, 10);
    assert_eq!(charge(&mut used, 10, 1).err(), Some(BudgetExceeded));
    assert_eq!(used, 10);
    // The total must not wrap around the limit.
    let mut near_max = usize::MAX - 1;
    assert_eq!(
        charge(&mut near_max, usize::MAX, 2).err(),
        Some(BudgetExceeded)
    );
    assert_eq!(near_max, usize::MAX - 1);
    assert!(charge(&mut near_max, usize::MAX, 1).is_ok());
    assert_eq!(near_max, usize::MAX);
}

#[test]
fn a_charge_pays_for_the_amount_it_added_and_no_more() {
    let mut used = 3;
    let debit = charge(&mut used, 100, 5).unwrap();
    assert_eq!(debit.amount(), 5);
    assert_eq!(used, 8);
}

#[test]
#[should_panic(expected = "was debited only")]
fn a_debit_that_does_not_cover_the_result_is_refused() {
    let [a, b, c] = [1, 2, 3].map(|n| one(part(n, n)));
    let two = a.cat(&b).unwrap();
    let debit = charge(&mut 0, usize::MAX, 2).unwrap();
    // Three occurrences were charged as two.
    let _ = two.concat(&c, debit);
}

#[test]
fn an_empty_operand_needs_no_coverage_and_uses_no_debit() {
    let list = left_fold(&parts(5));
    let debit = charge(&mut 0, usize::MAX, 0).unwrap();
    assert!(list.concat(&List::new(), debit).unwrap().ptr_eq(&list));
}

#[test]
fn doubling_under_a_real_limit_stops_before_the_list_outgrows_the_charge() {
    // Each doubling charges the length of its result. A limit of 1000 pays for
    // 2 + 4 + .. + 256 = 510 and refuses the 9th doubling (1022 in all).
    let (mut used, limit) = (0, 1000);
    let mut list = one(part(1, 1));
    let mut doublings = 0;
    // A refused charge gives no debit, so the list cannot be extended.
    while let Ok(debit) = charge(&mut used, limit, list.len() * 2) {
        list = list.concat(&list, debit).unwrap();
        doublings += 1;
    }
    assert_eq!(doublings, 8);
    assert_eq!(list.len(), 256);
    assert!(list.len() <= used);
    assert!(used <= limit);
    assert_eq!(charge(&mut used, limit, 512).err(), Some(BudgetExceeded));
    assert_eq!(used, 510, "the refused charge left the count unchanged");
}

/// The text of the module that defines the list, to check what it makes public.
fn list_source() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/persistent_list.rs"
    ))
    .unwrap()
}

#[test]
fn a_debit_can_only_be_made_by_the_meter_and_no_trait_can_stand_in_for_it() {
    let source = list_source();
    // No public trait: nothing outside the module can provide a debit.
    assert!(!source.contains("pub trait "), "no public trait");
    // `Debit` is not cloneable and its field is private.
    let at = source.find("pub struct Debit").expect("Debit is defined");
    let before = &source[..at];
    let derive = before.lines().rev().find(|l| l.contains("derive")).unwrap();
    assert!(
        !derive.contains("Clone") && !derive.contains("Copy"),
        "{derive}"
    );
    let body = &source[at..];
    let body = &body[..body.find('}').unwrap()];
    assert!(!body.contains("pub amount"), "the amount is private");
    // The only struct literal of a `Debit` is the one in the meter's `charge`.
    let literals: Vec<&str> = source
        .lines()
        .filter(|l| l.contains("Debit {"))
        .filter(|l| !l.contains("struct Debit {") && !l.contains("impl Debit {"))
        .collect();
    assert_eq!(literals, ["        Ok(Debit { amount })"]);
    // Every public function that returns a `Debit` is `charge` of the meter.
    let mut returning = Vec::new();
    for (at, _) in source.match_indices("pub fn ") {
        let signature = &source[at..];
        let signature = &signature[..signature.find(" {").unwrap_or(signature.len())];
        if let Some((name, returns)) = signature["pub fn ".len()..].split_once("->") {
            if returns.contains("Debit") {
                returning.push(name.split('(').next().unwrap().trim().to_string());
            }
        }
    }
    assert_eq!(returning, ["charge"], "public functions returning a Debit");
    // `concat` is the only public function that takes one.
    let taking: Vec<_> = source
        .match_indices("pub fn ")
        .filter_map(|(at, _)| {
            let text = &source[at..];
            let head = &text[..text.find(')').unwrap()];
            head.contains("debit: Debit").then(|| {
                head["pub fn ".len()..]
                    .split('(')
                    .next()
                    .unwrap()
                    .to_string()
            })
        })
        .collect();
    assert_eq!(taking, ["concat"]);
}
