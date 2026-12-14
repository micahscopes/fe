//! A persistent ordered list with constant-time concatenation.
//!
//! The list is a binary tree of shared nodes. Joining two lists allocates one
//! node and leaves both operands untouched, so a list may appear any number of
//! times inside another one without being copied. The number of elements is
//! the number of occurrences, counted with checked arithmetic; it can exceed
//! the number of distinct nodes.
//!
//! Every operation that visits the whole tree is iterative, with an explicit
//! stack: iteration in order, iteration over distinct nodes, mapping, equality,
//! hashing (cached in each node) and drop. None of them uses stack space in
//! proportion to the depth of the tree.
//!
//! Equality and hashing follow the sequence of elements, not the shape of the
//! tree: `(a ++ b) ++ c`, `a ++ (b ++ c)` and any other grouping of the same
//! elements are equal and hash alike, and appending the empty list changes
//! nothing. Two lists are equal when they have the same elements in the same
//! order, each compared with `T`'s own equality.
//!
//! Hashing keeps a polynomial digest of the sequence in every node, computed in
//! constant time from the digests of the two children (`digest(l ++ r) =
//! digest(l) * base^len(r) + digest(r)` modulo the prime `2^61 - 1`). The digest
//! depends only on the element hashes and their order. It rejects unequal lists
//! of equal length in constant time and is the whole `Hash` of a list. Equal
//! digests never prove equality: equal lists are confirmed by comparing
//! elements.
//!
//! # The invariant: every occurrence was charged
//!
//! A list can be much longer than its stored tree, because a list may be
//! concatenated with itself. The cost bound of the exact comparison below is
//! linear in the length `n`, not in the stored size, so it is a useful bound
//! only while `n` is bounded by something else. In the compiler that something
//! is the compile-time step budget: the evaluator charges the expanded size of
//! every code list when the list is built, so no list a program can build is
//! longer than the budget it paid.
//!
//! This module keeps that true by construction. The only operation that makes
//! a list share storage with another list, [`PersistentList::concat`], takes a
//! [`Debit`], and a `Debit` can only be made by [`Debit::charge`], which
//! debits an [`ExpansionLedger`] (a budget that really refuses when it is
//! used up). `concat` checks that the amount debited covers the length of the
//! result and panics otherwise. Everything else that is public builds lists
//! that cannot be longer than their stored size ([`PersistentList::new`],
//! [`PersistentList::singleton`], `FromIterator`, `From<Vec<T>>`), keeps the
//! length of an existing list (`clone`, [`PersistentList::try_map`]), or reads
//! a list. A list longer than its stored size can therefore only exist if the
//! amount of its length was debited from some ledger when it was built.
//!
//! What this does not do: it does not decide what the ledger is. The evaluator
//! (`fe-hir`, `ItemCode::append` and `push_init`) debits the compile-time step
//! counter, and charges the same amounts as before. Code that implements
//! `ExpansionLedger` with a ledger that never refuses has chosen to bypass the
//! limit, and nothing here can prevent it.
//!
//! **The bound depends on the charging rule.** If the charge for the expanded
//! size of a code list is ever replaced by something sublinear in the number
//! of occurrences, the bound on equality below no longer follows from the
//! budget, and the comparison must be revisited in the same change.
//!
//! # Exact comparison and its bound
//!
//! Equal digests are never taken as equality. The comparison skips pairs of
//! identical shared nodes, remembers every pair it has accepted, and takes one
//! of two routes, both iterative.
//!
//! - *Walk.* The two sequences are cut into aligned pieces with explicit
//!   stacks. At most `6n` counted steps and `O(n)` memory for two lists of `n`
//!   occurrences. It is used directly when the lists are not much longer than
//!   their stored trees.
//! - *Offset.* When the lists are much longer than their trees (for example a
//!   list appended to itself many times) the comparison works on pairs of
//!   nodes at a relative offset and remembers each distinct triple of two nodes
//!   and an offset, so repeated data is compared once per distinct triple. The
//!   number of triples is **not** bounded by a function of the stored size: two
//!   lists of `4k + 4` stored nodes can need at least `2^(k+1)` of them. So
//!   the offset route runs with a budget of `2n` tasks, and if the budget is
//!   used up it is abandoned and the walk route decides.
//!
//! Altogether a comparison of two lists of `n` occurrences counts at most
//! `8n + 1` steps. No bound in the stored size is claimed.

use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use salsa::SalsaValue;

/// The number of occurrences of a concatenation does not fit in `usize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListTooLong;

impl fmt::Display for ListTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the concatenated list has more elements than can be counted")
    }
}

impl std::error::Error for ListTooLong {}

/// A budget from which the expanded size of a list is paid. Implementing it
/// states that `debit` really consumes the budget and refuses when it is used
/// up; see the module documentation.
pub trait ExpansionLedger {
    /// The refusal of a debit: the budget is exhausted.
    type Error;

    /// Takes `amount` from the budget, or refuses and takes nothing.
    fn debit(&mut self, amount: usize) -> Result<(), Self::Error>;
}

/// The proof that `amount` was taken from an [`ExpansionLedger`]. Only
/// [`Debit::charge`] makes one, and [`PersistentList::concat`] consumes it, so
/// one debit pays for one concatenation.
#[derive(Debug)]
pub struct Debit {
    amount: usize,
}

impl Debit {
    /// Debits `amount` from `ledger`, or returns the ledger's refusal.
    pub fn charge<L: ExpansionLedger>(ledger: &mut L, amount: usize) -> Result<Self, L::Error> {
        ledger.debit(amount)?;
        Ok(Self { amount })
    }

    /// The amount that was debited.
    pub fn amount(&self) -> usize {
        self.amount
    }
}

/// A plain counting budget: refuses a debit that would take the total past the
/// limit. For callers that have no budget of their own, such as tests.
#[derive(Clone, Debug)]
pub struct StepLedger {
    limit: usize,
    used: usize,
}

/// A [`StepLedger`] refused a debit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedgerExhausted;

impl StepLedger {
    pub const fn new(limit: usize) -> Self {
        Self { limit, used: 0 }
    }

    /// A ledger that only refuses a total beyond `usize::MAX`.
    pub const fn unlimited() -> Self {
        Self::new(usize::MAX)
    }

    pub fn used(&self) -> usize {
        self.used
    }
}

impl ExpansionLedger for StepLedger {
    type Error = LedgerExhausted;

    fn debit(&mut self, amount: usize) -> Result<(), LedgerExhausted> {
        self.used = self
            .used
            .checked_add(amount)
            .filter(|used| *used <= self.limit)
            .ok_or(LedgerExhausted)?;
        Ok(())
    }
}

/// An immutable sequence whose clones and concatenations share storage.
#[derive(SalsaValue)]
pub struct PersistentList<T> {
    // SAFETY: the nodes own only values of type `T` and shared pointers to
    // other nodes; they hold no reference into the database.
    #[salsa_value(unsafe(prove(T: SalsaValue)))]
    root: Option<Arc<Node<T>>>,
}

/// The prime modulus of the sequence digest, `2^61 - 1`.
const DIGEST_MODULUS: u64 = (1 << 61) - 1;
/// The base of the sequence digest, fixed so that digests are reproducible.
const DIGEST_BASE: u64 = 0x0b7e_1516_28ae_d2a6;

fn add_mod(a: u64, b: u64) -> u64 {
    let sum = a + b;
    if sum >= DIGEST_MODULUS {
        sum - DIGEST_MODULUS
    } else {
        sum
    }
}

fn mul_mod(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    let low = (product & u128::from(DIGEST_MODULUS)) as u64;
    let high = (product >> 61) as u64;
    let mut sum = low + high;
    while sum >= DIGEST_MODULUS {
        sum -= DIGEST_MODULUS;
    }
    sum
}

/// What a node knows about its sequence: the digest of the element hashes in
/// order and `base^len`, which is what lets two digests be joined in constant
/// time. Neither depends on how the sequence is grouped.
#[derive(Clone, Copy)]
struct Sig {
    digest: u64,
    power: u64,
}

impl Sig {
    fn leaf(element_hash: u64) -> Self {
        Self {
            digest: element_hash % DIGEST_MODULUS,
            power: DIGEST_BASE,
        }
    }

    fn join(left: Self, right: Self) -> Self {
        Self {
            digest: add_mod(mul_mod(left.digest, right.power), right.digest),
            power: mul_mod(left.power, right.power),
        }
    }
}

enum Node<T> {
    Leaf { value: T, sig: Sig },
    Join(Join<T>),
}

/// A node with two children. The children are `None` only while the node is
/// being dropped.
struct Join<T> {
    left: Option<Arc<Node<T>>>,
    right: Option<Arc<Node<T>>>,
    len: usize,
    sig: Sig,
}

impl<T> Node<T> {
    fn len(&self) -> usize {
        match self {
            Self::Leaf { .. } => 1,
            Self::Join(join) => join.len,
        }
    }

    fn sig(&self) -> Sig {
        match self {
            Self::Leaf { sig, .. } => *sig,
            Self::Join(join) => join.sig,
        }
    }
}

impl<T> Join<T> {
    fn new(left: Arc<Node<T>>, right: Arc<Node<T>>) -> Result<Self, ListTooLong> {
        let len = left.len().checked_add(right.len()).ok_or(ListTooLong)?;
        let sig = Sig::join(left.sig(), right.sig());
        Ok(Self {
            left: Some(left),
            right: Some(right),
            len,
            sig,
        })
    }

    fn children(&self) -> (&Arc<Node<T>>, &Arc<Node<T>>) {
        match (&self.left, &self.right) {
            (Some(left), Some(right)) => (left, right),
            _ => unreachable!("a live node has both children"),
        }
    }
}

impl<T> Drop for Join<T> {
    /// Releases a long chain of exclusively owned nodes without recursion.
    fn drop(&mut self) {
        let mut pending: Vec<Arc<Node<T>>> = Vec::new();
        pending.extend(self.left.take());
        pending.extend(self.right.take());
        while let Some(node) = pending.pop() {
            if let Some(Node::Join(mut join)) = Arc::into_inner(node) {
                pending.extend(join.left.take());
                pending.extend(join.right.take());
            }
        }
    }
}

/// A leaf holding `value`, signed with the hash of the value, which includes
/// everything that distinguishes two elements (for code fragments: kind,
/// origin and spliced values).
fn leaf<T: Hash>(value: T) -> Node<T> {
    let mut hasher = FxHasher::default();
    value.hash(&mut hasher);
    Node::Leaf {
        sig: Sig::leaf(hasher.finish()),
        value,
    }
}

impl<T> PersistentList<T> {
    /// The empty list.
    pub const fn new() -> Self {
        Self { root: None }
    }

    /// The number of occurrences, counting an element once for each place it
    /// appears.
    pub fn len(&self) -> usize {
        self.root.as_ref().map_or(0, |root| root.len())
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Whether both lists are the same shared tree.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.root, &other.root) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Every occurrence, in order, with an explicit stack.
    pub fn iter(&self) -> Iter<'_, T> {
        Iter {
            stack: self.root.as_deref().into_iter().collect(),
            remaining: self.len(),
        }
    }

    /// Every distinct node once, in the order of its first occurrence. A list
    /// that repeats a shared subtree yields its elements once.
    pub fn iter_distinct(&self) -> DistinctIter<'_, T> {
        DistinctIter {
            stack: self.root.as_deref().into_iter().collect(),
            seen: FxHashSet::default(),
        }
    }

    /// The first element in the order of the list, if any.
    pub fn first(&self) -> Option<&T> {
        self.iter().next()
    }
}

impl<T: Hash> PersistentList<T> {
    /// A list of one element.
    pub fn singleton(value: T) -> Self {
        Self {
            root: Some(Arc::new(leaf(value))),
        }
    }

    /// The elements of `self` followed by the elements of `other`. Neither
    /// operand is copied or changed.
    ///
    /// This is the only operation that makes lists share storage, so it is
    /// the only place a list can become longer than its stored size. It
    /// consumes a [`Debit`], and the amount debited must cover the length of
    /// the result: the occurrences of the result were paid for. A debit that
    /// does not cover them is a bug in the caller and panics. An empty operand
    /// returns the other operand and uses the debit for nothing.
    pub fn concat(&self, other: &Self, debit: Debit) -> Result<Self, ListTooLong> {
        let len = self.len().checked_add(other.len()).ok_or(ListTooLong)?;
        match (&self.root, &other.root) {
            (None, _) => Ok(other.clone()),
            (_, None) => Ok(self.clone()),
            (Some(left), Some(right)) => {
                assert!(
                    len <= debit.amount,
                    "a list of {len} occurrences was debited only {}",
                    debit.amount
                );
                Ok(Self {
                    root: Some(Arc::new(Node::Join(Join::new(
                        Arc::clone(left),
                        Arc::clone(right),
                    )?))),
                })
            }
        }
    }

    /// Maps every distinct leaf once and keeps the shape of the tree, so the
    /// result shares storage exactly as the original does. The first error
    /// stops the mapping. The result has the length of the original, so it
    /// needs no debit: the occurrences were paid for when the original was
    /// built.
    pub fn try_map<U: Hash, E>(
        &self,
        mut map: impl FnMut(&T) -> Result<U, E>,
    ) -> Result<PersistentList<U>, E> {
        let Some(root) = self.root.as_deref() else {
            return Ok(PersistentList::new());
        };
        let mut done: FxHashMap<*const Node<T>, Arc<Node<U>>> = FxHashMap::default();
        let mut stack = vec![root];
        while let Some(node) = stack.last().copied() {
            let key = node as *const Node<T>;
            if done.contains_key(&key) {
                stack.pop();
                continue;
            }
            match node {
                Node::Leaf { value, .. } => {
                    let value = map(value)?;
                    done.insert(key, Arc::new(leaf(value)));
                    stack.pop();
                }
                Node::Join(join) => {
                    let (left, right) = join.children();
                    let left_key = Arc::as_ptr(left);
                    let right_key = Arc::as_ptr(right);
                    match (done.get(&left_key), done.get(&right_key)) {
                        (Some(mapped_left), Some(mapped_right)) => {
                            let mapped =
                                Join::new(Arc::clone(mapped_left), Arc::clone(mapped_right))
                                    .expect("a mapped list keeps the length of its original");
                            done.insert(key, Arc::new(Node::Join(mapped)));
                            stack.pop();
                        }
                        (left_done, right_done) => {
                            if right_done.is_none() {
                                stack.push(&**right);
                            }
                            if left_done.is_none() {
                                stack.push(&**left);
                            }
                        }
                    }
                }
            }
        }
        Ok(PersistentList {
            root: done.remove(&(root as *const Node<T>)),
        })
    }
}

impl<T> Default for PersistentList<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Clone for PersistentList<T> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
        }
    }
}

/// Builds a balanced tree, so the tree is as shallow as its length allows.
/// Every element is stored once, so the list is no longer than its stored
/// size and needs no debit.
impl<T: Hash> FromIterator<T> for PersistentList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut level: Vec<Arc<Node<T>>> = iter
            .into_iter()
            .map(|value| Arc::new(leaf(value)))
            .collect();
        while level.len() > 1 {
            let mut next = Vec::with_capacity(level.len().div_ceil(2));
            let mut nodes = level.into_iter();
            while let Some(left) = nodes.next() {
                match nodes.next() {
                    Some(right) => next.push(Arc::new(Node::Join(
                        Join::new(left, right)
                            .expect("a list held in memory has a countable length"),
                    ))),
                    None => next.push(left),
                }
            }
            level = next;
        }
        Self { root: level.pop() }
    }
}

impl<T: Hash> From<Vec<T>> for PersistentList<T> {
    fn from(values: Vec<T>) -> Self {
        values.into_iter().collect()
    }
}

impl<'a, T> IntoIterator for &'a PersistentList<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Iterates the occurrences of a list in order.
pub struct Iter<'a, T> {
    stack: Vec<&'a Node<T>>,
    remaining: usize,
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        let mut node = self.stack.pop()?;
        loop {
            match node {
                Node::Leaf { value, .. } => {
                    self.remaining -= 1;
                    return Some(value);
                }
                Node::Join(join) => {
                    let (left, right) = join.children();
                    self.stack.push(&**right);
                    node = &**left;
                }
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {}

/// Iterates the distinct leaves of a list in the order of first occurrence.
pub struct DistinctIter<'a, T> {
    stack: Vec<&'a Node<T>>,
    seen: FxHashSet<*const Node<T>>,
}

impl<'a, T> Iterator for DistinctIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        while let Some(node) = self.stack.pop() {
            if !self.seen.insert(node as *const Node<T>) {
                continue;
            }
            match node {
                Node::Leaf { value, .. } => return Some(value),
                Node::Join(join) => {
                    let (left, right) = join.children();
                    self.stack.push(&**right);
                    self.stack.push(&**left);
                }
            }
        }
        None
    }
}

impl<T: PartialEq> PartialEq for PersistentList<T> {
    fn eq(&self, other: &Self) -> bool {
        self.equal_counting_work(other).0
    }
}

impl<T: Eq> Eq for PersistentList<T> {}

impl<T: PartialEq> PersistentList<T> {
    /// Compares two lists as sequences of elements and reports how many steps
    /// the comparison took. A step is one pair of nodes taken from a work
    /// list or one node expanded to line two sequences up. The count is what
    /// the tests bound; it is not part of the meaning of equality.
    #[doc(hidden)]
    pub fn equal_counting_work(&self, other: &Self) -> (bool, usize) {
        let mut work = 0;
        let equal = match (&self.root, &other.root) {
            (None, None) => true,
            (Some(a), Some(b)) => nodes_equal(a, b, &mut work),
            _ => false,
        };
        (equal, work)
    }
}

/// Whether the sequences of two nodes are equal. Lengths and digests are
/// compared first, and identical nodes are equal at once; only then are
/// elements compared.
///
/// For two lists of `n` occurrences the comparison counts at most `8n + 1`
/// steps: the offset route is given `2n` tasks and stops with the `2n + 1`th,
/// and the walk route takes at most `6n`. The count of distinct nodes that
/// chooses the route is not counted; it visits at most `n / 4 + 1` nodes of
/// each list. The bound is in occurrences, which the module documentation
/// explains are always paid for in the compiler, and not in the stored size.
fn nodes_equal<T: PartialEq>(a: &Arc<Node<T>>, b: &Arc<Node<T>>, work: &mut usize) -> bool {
    if Arc::ptr_eq(a, b) {
        return true;
    }
    if a.len() != b.len() || a.sig().digest != b.sig().digest {
        return false;
    }
    // Choose the route by comparing the length with the stored trees, looking
    // at no more nodes than a route that walks the length would visit.
    let walk_limit = a.len() / 4 + 1;
    let mut stored = 0;
    let little_sharing = at_least_distinct_nodes(a, walk_limit, &mut stored)
        || at_least_distinct_nodes(b, walk_limit, &mut stored);
    if little_sharing {
        return walk_equal(a, b, work);
    }
    match offset_equal(a, b, work, a.len().saturating_mul(2)) {
        Some(equal) => equal,
        None => walk_equal(a, b, work),
    }
}

/// Counts distinct nodes of the tree below `root` into `stored` and stops with
/// `true` as soon as `stored` reaches `limit`.
fn at_least_distinct_nodes<T>(root: &Arc<Node<T>>, limit: usize, stored: &mut usize) -> bool {
    let mut seen: FxHashSet<*const Node<T>> = FxHashSet::default();
    let mut stack: Vec<&Node<T>> = vec![&**root];
    while let Some(node) = stack.pop() {
        if !seen.insert(node as *const Node<T>) {
            continue;
        }
        *stored += 1;
        if *stored >= limit {
            return true;
        }
        if let Node::Join(join) = node {
            let (left, right) = join.children();
            stack.push(&**right);
            stack.push(&**left);
        }
    }
    false
}

/// Compares two sequences of the same length `n` by walking both. Every pair
/// that is taken covers an interval of the sequence, and every node occurrence
/// of the two expansion trees (at most `2n - 1` each) is in at most one pair
/// or is split once, so at most `6n` steps are counted and the memory is
/// `O(n)`. For lists with little sharing the pairs are few and the work is
/// proportional to the length.
///
/// The two sequences are cut into pieces of equal length by repeatedly
/// splitting the longer of the two nodes at the front of each side. Pieces
/// that are the same node are skipped, pieces whose digests differ prove the
/// lists unequal, a pair of pieces already accepted is not compared again, and
/// a pair of leaves is compared with `T`'s equality. A pair of pieces whose
/// children have equal lengths is compared child by child without cutting.
fn walk_equal<T: PartialEq>(a: &Arc<Node<T>>, b: &Arc<Node<T>>, work: &mut usize) -> bool {
    let mut accepted: FxHashSet<(*const Node<T>, *const Node<T>)> = FxHashSet::default();
    let mut pairs: Vec<(&Node<T>, &Node<T>)> = vec![(&**a, &**b)];
    let mut front_a: Vec<&Node<T>> = Vec::new();
    let mut front_b: Vec<&Node<T>> = Vec::new();
    while let Some((x, y)) = pairs.pop() {
        *work += 1;
        if std::ptr::eq(x, y) {
            continue;
        }
        if x.sig().digest != y.sig().digest {
            return false;
        }
        if !accepted.insert((x as *const Node<T>, y as *const Node<T>)) {
            continue;
        }
        match (x, y) {
            (Node::Leaf { value: p, .. }, Node::Leaf { value: q, .. }) => {
                if p != q {
                    return false;
                }
            }
            (Node::Join(p), Node::Join(q)) => {
                let ((pl, pr), (ql, qr)) = (p.children(), q.children());
                if pl.len() == ql.len() {
                    pairs.push((&**pr, &**qr));
                    pairs.push((&**pl, &**ql));
                    continue;
                }
                front_a.clear();
                front_b.clear();
                front_a.extend([&**pr, &**pl]);
                front_b.extend([&**qr, &**ql]);
                while let (Some(s), Some(t)) = (front_a.pop(), front_b.pop()) {
                    *work += 1;
                    match s.len().cmp(&t.len()) {
                        std::cmp::Ordering::Equal => pairs.push((s, t)),
                        std::cmp::Ordering::Greater => {
                            let Node::Join(join) = s else {
                                unreachable!("a node longer than another has two children")
                            };
                            let (left, right) = join.children();
                            front_a.extend([&**right, &**left]);
                            front_b.push(t);
                        }
                        std::cmp::Ordering::Less => {
                            let Node::Join(join) = t else {
                                unreachable!("a node longer than another has two children")
                            };
                            let (left, right) = join.children();
                            front_b.extend([&**right, &**left]);
                            front_a.push(s);
                        }
                    }
                }
            }
            _ => return false,
        }
    }
    true
}

/// Compares two sequences of the same length when they are much longer than
/// their stored trees. A task is two nodes and the position of the second
/// relative to the first; it asks whether the two agree where they overlap.
/// The longer node of a task is split into its children (the children keep
/// their own offsets), tasks without overlap are dropped, and each distinct
/// task is done once, so data repeated by sharing is compared once for each
/// distinct pair of nodes and offset, not once for each occurrence. Identical
/// nodes at offset zero and nodes with different digests at offset zero are
/// settled without splitting.
///
/// Work is the number of distinct tasks. For two trees that share their parts
/// in the same way it is proportional to the number of distinct node pairs.
/// The number of tasks is **not** bounded by a function of the stored size:
/// for two lists of `4k + 4` nodes that hold one repeated element in blocks of
/// `2^k` and `2^k + 1` there are at least `2^(k+1)` tasks (one for each
/// relative position of a block of one list inside a block of the other), and
/// two spines of one shared block compared in opposite groupings need about
/// `n^2 / 512` tasks for `n` elements.
///
/// So the route has a budget: when more than `budget` tasks have been taken
/// from the stack it returns `None` and the caller decides by another route.
/// A result of `Some` is exact: `Some(false)` is returned only for a
/// disagreement between two leaves or between the digests of two equal-length
/// nodes at offset zero, and `Some(true)` only when every task has been done.
fn offset_equal<T: PartialEq>(
    a: &Arc<Node<T>>,
    b: &Arc<Node<T>>,
    work: &mut usize,
    budget: usize,
) -> Option<bool> {
    type Offset = i128;
    let mut done: FxHashSet<(*const Node<T>, *const Node<T>, Offset)> = FxHashSet::default();
    let mut tasks: Vec<(&Node<T>, &Node<T>, Offset)> = vec![(&**a, &**b, 0)];
    let mut taken = 0usize;
    while let Some((x, y, shift)) = tasks.pop() {
        taken += 1;
        *work += 1;
        if taken > budget {
            return None;
        }
        let (len_x, len_y) = (x.len() as Offset, y.len() as Offset);
        if shift >= len_x || shift + len_y <= 0 {
            continue;
        }
        if shift == 0 && len_x == len_y {
            if std::ptr::eq(x, y) {
                continue;
            }
            if x.sig().digest != y.sig().digest {
                return Some(false);
            }
        }
        if !done.insert((x as *const Node<T>, y as *const Node<T>, shift)) {
            continue;
        }
        match (x, y) {
            (Node::Leaf { value: p, .. }, Node::Leaf { value: q, .. }) => {
                // Two leaves overlap only at offset zero.
                if p != q {
                    return Some(false);
                }
            }
            (Node::Join(join), _) if len_x >= len_y || matches!(y, Node::Leaf { .. }) => {
                let (left, right) = join.children();
                tasks.push((&**right, y, shift - left.len() as Offset));
                tasks.push((&**left, y, shift));
            }
            (_, Node::Join(join)) => {
                let (left, right) = join.children();
                tasks.push((x, &**right, shift + left.len() as Offset));
                tasks.push((x, &**left, shift));
            }
            _ => unreachable!("a leaf is paired with a leaf or split on the other side"),
        }
    }
    Some(true)
}

/// The hash is the length and the digest of the sequence of element hashes,
/// so lists with the same elements in the same order hash alike whatever their
/// grouping.
impl<T> Hash for PersistentList<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.len());
        state.write_u64(self.root.as_ref().map_or(0, |root| root.sig().digest));
    }
}

/// Prints the length and the first few elements, never the whole expansion.
impl<T: fmt::Debug> fmt::Debug for PersistentList<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SHOWN: usize = 8;
        write!(f, "PersistentList(len {}) [", self.len())?;
        for (index, value) in self.iter().take(SHOWN).enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            value.fmt(f)?;
        }
        if self.len() > SHOWN {
            f.write_str(", ..")?;
        }
        f.write_str("]")
    }
}
