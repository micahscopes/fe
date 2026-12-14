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
//! Equality and hashing follow the shape of the tree: two lists are equal when
//! their trees have the same shape and equal leaves. A list is equal to its
//! clones in constant time, and shared subtrees are compared once.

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

/// An immutable sequence whose clones and concatenations share storage.
#[derive(SalsaValue)]
pub struct PersistentList<T> {
    // SAFETY: the nodes own only values of type `T` and shared pointers to
    // other nodes; they hold no reference into the database.
    #[salsa_value(unsafe(prove(T: SalsaValue)))]
    root: Option<Arc<Node<T>>>,
}

enum Node<T> {
    Leaf { value: T, hash: u64 },
    Join(Join<T>),
}

/// A node with two children. The children are `None` only while the node is
/// being dropped.
struct Join<T> {
    left: Option<Arc<Node<T>>>,
    right: Option<Arc<Node<T>>>,
    len: usize,
    hash: u64,
}

impl<T> Node<T> {
    fn len(&self) -> usize {
        match self {
            Self::Leaf { .. } => 1,
            Self::Join(join) => join.len,
        }
    }

    fn hash(&self) -> u64 {
        match self {
            Self::Leaf { hash, .. } => *hash,
            Self::Join(join) => join.hash,
        }
    }
}

impl<T> Join<T> {
    fn new(left: Arc<Node<T>>, right: Arc<Node<T>>) -> Result<Self, ListTooLong> {
        let len = left.len().checked_add(right.len()).ok_or(ListTooLong)?;
        let mut hasher = FxHasher::default();
        hasher.write_u64(left.hash());
        hasher.write_u64(right.hash());
        Ok(Self {
            left: Some(left),
            right: Some(right),
            len,
            hash: hasher.finish(),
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

fn leaf_hash<T: Hash>(value: &T) -> u64 {
    let mut hasher = FxHasher::default();
    value.hash(&mut hasher);
    hasher.finish()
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
        let hash = leaf_hash(&value);
        Self {
            root: Some(Arc::new(Node::Leaf { value, hash })),
        }
    }

    /// The elements of `self` followed by the elements of `other`. Neither
    /// operand is copied or changed.
    pub fn concat(&self, other: &Self) -> Result<Self, ListTooLong> {
        match (&self.root, &other.root) {
            (None, _) => Ok(other.clone()),
            (_, None) => Ok(self.clone()),
            (Some(left), Some(right)) => Ok(Self {
                root: Some(Arc::new(Node::Join(Join::new(
                    Arc::clone(left),
                    Arc::clone(right),
                )?))),
            }),
        }
    }

    /// Maps every distinct leaf once and keeps the shape of the tree, so the
    /// result shares storage exactly as the original does. The first error
    /// stops the mapping.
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
                    let hash = leaf_hash(&value);
                    done.insert(key, Arc::new(Node::Leaf { value, hash }));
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
impl<T: Hash> FromIterator<T> for PersistentList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut level: Vec<Arc<Node<T>>> = iter
            .into_iter()
            .map(|value| {
                let hash = leaf_hash(&value);
                Arc::new(Node::Leaf { value, hash })
            })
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
        match (&self.root, &other.root) {
            (None, None) => true,
            (Some(a), Some(b)) => shape_eq(a, b),
            _ => false,
        }
    }
}

impl<T: Eq> Eq for PersistentList<T> {}

/// Compares two trees by shape and leaves. Each pair of nodes is compared at
/// most once, so shared subtrees do not repeat work.
fn shape_eq<T: PartialEq>(a: &Arc<Node<T>>, b: &Arc<Node<T>>) -> bool {
    let mut seen: FxHashSet<(*const Node<T>, *const Node<T>)> = FxHashSet::default();
    let mut stack = vec![(&**a, &**b)];
    while let Some((x, y)) = stack.pop() {
        if std::ptr::eq(x, y) || !seen.insert((x as *const Node<T>, y as *const Node<T>)) {
            continue;
        }
        if x.len() != y.len() || x.hash() != y.hash() {
            return false;
        }
        match (x, y) {
            (Node::Leaf { value: p, .. }, Node::Leaf { value: q, .. }) => {
                if p != q {
                    return false;
                }
            }
            (Node::Join(p), Node::Join(q)) => {
                let ((pl, pr), (ql, qr)) = (p.children(), q.children());
                stack.push((&**pr, &**qr));
                stack.push((&**pl, &**ql));
            }
            _ => return false,
        }
    }
    true
}

impl<T> Hash for PersistentList<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.len());
        state.write_u64(self.root.as_ref().map_or(0, |root| root.hash()));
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
