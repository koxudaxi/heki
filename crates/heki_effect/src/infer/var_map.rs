//! Maps from the variables of one function that copies share, for the narrowed types at the
//! entry of each block ([`super::Narrowed`]): a block mostly keeps what the checks before its
//! predecessor narrow, so a copy for the next block costs nothing, and a change copies only the
//! nodes above the variable it changes. A function testing many values one after another holds
//! as many maps as blocks, and they share their entries instead of each holding all of them.
//!
//! A map is a Patricia trie over the numbers of the variables, branching on the lowest bit at
//! which two keys differ. One set of entries has one shape, so a meet or a union of two maps grown
//! from one walks only the nodes where they differ, and two maps of the same entries hash and
//! compare alike.

use heki_ir::VarId;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// A map from the variables of one function to `T`.
pub(crate) struct VarMap<T>(Option<Rc<Node<T>>>);

enum Node<T> {
    Leaf(u32, T),
    /// The keys whose bits below `bit` are `prefix`: those with `bit` clear under `low`, the
    /// others under `high`, each side holding at least one.
    Branch {
        prefix: u32,
        bit: u32,
        low: Rc<Node<T>>,
        high: Rc<Node<T>>,
    },
}

impl<T> Clone for VarMap<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Default for VarMap<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Eq> PartialEq for VarMap<T> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => equal(a, b),
            (a, b) => a.is_none() && b.is_none(),
        }
    }
}

impl<T> VarMap<T> {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub(crate) fn clear(&mut self) {
        self.0 = None;
    }

    pub(crate) fn get(&self, var: VarId) -> Option<&T> {
        find(self.0.as_deref()?, var.0)
    }

    pub(crate) fn insert(&mut self, var: VarId, value: T) {
        self.extend(Self(Some(Rc::new(Node::Leaf(var.0, value)))));
    }

    /// Adds the entries of `other`, in place of those of the same variables.
    pub(crate) fn extend(&mut self, other: Self) {
        self.0 = match (self.0.take(), other.0) {
            (Some(a), Some(b)) => Some(union(&a, &b)),
            (a, b) => b.or(a),
        };
    }

    /// The variables both maps hold, each with what `join` makes of its two values (`self`'s
    /// first), where it makes something. `join` of two equal values gives that value back: a
    /// part both maps share is kept whole.
    pub(crate) fn meet(&self, other: &Self, join: impl Fn(&T, &T) -> Option<T>) -> Self {
        Self(match (&self.0, &other.0) {
            (Some(a), Some(b)) => meet(a, b, &join),
            _ => None,
        })
    }

    /// The map `f` makes of each of `maps`, of what it gives for each entry: an entry many maps
    /// share is converted once.
    pub(crate) fn filter_map_each<'m, U>(
        maps: impl IntoIterator<Item = &'m Self>,
        f: impl Fn(VarId, &T) -> Option<U>,
    ) -> Vec<VarMap<U>>
    where
        T: 'm,
    {
        let mut done = FxHashMap::default();
        let f = |key, value: &T| f(VarId(key), value);
        (maps.into_iter())
            .map(|m| {
                VarMap(
                    m.0.as_ref()
                        .and_then(|root| filter_map(root, &mut done, &f)),
                )
            })
            .collect()
    }

    /// A number for each of `maps`, one for maps of equal entries: 0 for an empty map, then from 1
    /// in the order of the maps. Also how many numbers there are.
    pub(crate) fn numbered(maps: &[Self]) -> (Vec<usize>, usize)
    where
        T: Hash + Eq,
    {
        let mut hashes = FxHashMap::default();
        // The first map of each number (number 1 first), and the numbers by hash.
        let mut firsts: Vec<&Rc<Node<T>>> = Vec::new();
        let mut by_hash: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        let numbers = (maps.iter())
            .map(|m| {
                let Some(root) = &m.0 else {
                    return 0;
                };
                let alike = by_hash.entry(hash(root, &mut hashes)).or_default();
                if let Some(number) = alike.iter().find(|n| equal(firsts[**n - 1], root)) {
                    return *number;
                }
                firsts.push(root);
                alike.push(firsts.len());
                firsts.len()
            })
            .collect();
        (numbers, firsts.len() + 1)
    }
}

/// The value of `key` under `node`.
fn find<T>(mut node: &Node<T>, key: u32) -> Option<&T> {
    loop {
        match node {
            Node::Leaf(k, value) => return (*k == key).then_some(value),
            Node::Branch { bit, low, high, .. } => node = if key & bit == 0 { low } else { high },
        }
    }
}

/// The bits of `key` below `bit`.
fn below(key: u32, bit: u32) -> u32 {
    key & (bit - 1)
}

/// The bits the keys under `node` share: a leaf's key, a branch's prefix.
fn prefix<T>(node: &Node<T>) -> u32 {
    match node {
        Node::Leaf(key, _) => *key,
        Node::Branch { prefix, .. } => *prefix,
    }
}

fn new_branch<T>(prefix: u32, bit: u32, low: Rc<Node<T>>, high: Rc<Node<T>>) -> Rc<Node<T>> {
    Rc::new(Node::Branch {
        prefix,
        bit,
        low,
        high,
    })
}

/// A branch over `low` and `high`, or the one side that holds entries.
fn branch<T>(
    prefix: u32,
    bit: u32,
    low: Option<Rc<Node<T>>>,
    high: Option<Rc<Node<T>>>,
) -> Option<Rc<Node<T>>> {
    match (low, high) {
        (Some(low), Some(high)) => Some(new_branch(prefix, bit, low, high)),
        (one, None) | (None, one) => one,
    }
}

/// The branch over `a` and `b`, whose keys first differ below the bits each of them branches on.
fn link<T>(a: Rc<Node<T>>, b: Rc<Node<T>>) -> Rc<Node<T>> {
    let (p, q) = (prefix(&a), prefix(&b));
    let bit = (p ^ q) & (p ^ q).wrapping_neg();
    let (low, high) = if p & bit == 0 { (a, b) } else { (b, a) };
    new_branch(below(p, bit), bit, low, high)
}

/// `node` with the leaf `leaf` of `key` added, in place of its own leaf of `key` where `replace`.
fn put<T>(node: &Rc<Node<T>>, leaf: &Rc<Node<T>>, key: u32, replace: bool) -> Rc<Node<T>> {
    match &**node {
        Node::Leaf(k, _) if *k == key => if replace { leaf } else { node }.clone(),
        Node::Branch {
            prefix,
            bit,
            low,
            high,
        } if below(key, *bit) == *prefix => {
            if key & bit == 0 {
                new_branch(*prefix, *bit, put(low, leaf, key, replace), high.clone())
            } else {
                new_branch(*prefix, *bit, low.clone(), put(high, leaf, key, replace))
            }
        }
        _ => link(node.clone(), leaf.clone()),
    }
}

/// The entries of `a` and `b`, those of `b` in place of `a`'s of the same keys.
fn union<T>(a: &Rc<Node<T>>, b: &Rc<Node<T>>) -> Rc<Node<T>> {
    if Rc::ptr_eq(a, b) {
        return a.clone();
    }
    match (&**a, &**b) {
        (_, Node::Leaf(key, _)) => put(a, b, *key, true),
        (Node::Leaf(key, _), _) => put(b, a, *key, false),
        (
            Node::Branch {
                prefix: p,
                bit: m,
                low: a_low,
                high: a_high,
            },
            Node::Branch {
                prefix: q,
                bit: n,
                low: b_low,
                high: b_high,
            },
        ) => {
            if (p, m) == (q, n) {
                new_branch(*p, *m, union(a_low, b_low), union(a_high, b_high))
            } else if m < n && below(*q, *m) == *p {
                if q & m == 0 {
                    new_branch(*p, *m, union(a_low, b), a_high.clone())
                } else {
                    new_branch(*p, *m, a_low.clone(), union(a_high, b))
                }
            } else if n < m && below(*p, *n) == *q {
                if p & n == 0 {
                    new_branch(*q, *n, union(a, b_low), b_high.clone())
                } else {
                    new_branch(*q, *n, b_low.clone(), union(a, b_high))
                }
            } else {
                link(a.clone(), b.clone())
            }
        }
    }
}

/// [`VarMap::meet`] of the entries under `a` and `b`.
fn meet<T>(
    a: &Rc<Node<T>>,
    b: &Rc<Node<T>>,
    join: &impl Fn(&T, &T) -> Option<T>,
) -> Option<Rc<Node<T>>> {
    if Rc::ptr_eq(a, b) {
        return Some(a.clone());
    }
    match (&**a, &**b) {
        (Node::Leaf(key, x), _) => {
            let joined = join(x, find(b, *key)?)?;
            Some(Rc::new(Node::Leaf(*key, joined)))
        }
        (_, Node::Leaf(key, y)) => {
            let joined = join(find(a, *key)?, y)?;
            Some(Rc::new(Node::Leaf(*key, joined)))
        }
        (
            Node::Branch {
                prefix: p,
                bit: m,
                low: a_low,
                high: a_high,
            },
            Node::Branch {
                prefix: q,
                bit: n,
                low: b_low,
                high: b_high,
            },
        ) => {
            if (p, m) == (q, n) {
                branch(*p, *m, meet(a_low, b_low, join), meet(a_high, b_high, join))
            } else if m < n && below(*q, *m) == *p {
                meet(if q & m == 0 { a_low } else { a_high }, b, join)
            } else if n < m && below(*p, *n) == *q {
                meet(a, if p & n == 0 { b_low } else { b_high }, join)
            } else {
                None
            }
        }
    }
}

/// [`VarMap::filter_map_each`] under `node`, with the nodes converted so far.
fn filter_map<T, U>(
    node: &Rc<Node<T>>,
    done: &mut FxHashMap<*const Node<T>, Option<Rc<Node<U>>>>,
    f: &impl Fn(u32, &T) -> Option<U>,
) -> Option<Rc<Node<U>>> {
    if let Some(converted) = done.get(&Rc::as_ptr(node)) {
        return converted.clone();
    }
    let converted = match &**node {
        Node::Leaf(key, value) => f(*key, value).map(|v| Rc::new(Node::Leaf(*key, v))),
        Node::Branch {
            prefix,
            bit,
            low,
            high,
        } => branch(
            *prefix,
            *bit,
            filter_map(low, done, f),
            filter_map(high, done, f),
        ),
    };
    done.insert(Rc::as_ptr(node), converted.clone());
    converted
}

/// The hash of the entries under `node`, with those of the nodes hashed so far.
fn hash<T: Hash>(node: &Rc<Node<T>>, hashes: &mut FxHashMap<*const Node<T>, u64>) -> u64 {
    if let Some(known) = hashes.get(&Rc::as_ptr(node)) {
        return *known;
    }
    let mut hasher = FxHasher::default();
    match &**node {
        Node::Leaf(key, value) => (key, value).hash(&mut hasher),
        Node::Branch {
            prefix,
            bit,
            low,
            high,
        } => (prefix, bit, hash(low, hashes), hash(high, hashes)).hash(&mut hasher),
    }
    let out = hasher.finish();
    hashes.insert(Rc::as_ptr(node), out);
    out
}

/// Whether `a` and `b` hold the same entries: then they have the same shape.
fn equal<T: Eq>(a: &Rc<Node<T>>, b: &Rc<Node<T>>) -> bool {
    Rc::ptr_eq(a, b)
        || match (&**a, &**b) {
            (Node::Leaf(k, x), Node::Leaf(key, y)) => k == key && x == y,
            (
                Node::Branch {
                    prefix: p,
                    bit: m,
                    low: a_low,
                    high: a_high,
                },
                Node::Branch {
                    prefix: q,
                    bit: n,
                    low: b_low,
                    high: b_high,
                },
            ) => (p, m) == (q, n) && equal(a_low, b_low) && equal(a_high, b_high),
            _ => false,
        }
}

#[cfg(test)]
mod tests;
