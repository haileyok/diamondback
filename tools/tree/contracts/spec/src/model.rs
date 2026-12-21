//! Lemmas/Memory/Model and Lemmas/Node/Relinking: what each function of edit.rt does to what is in memory, step by step as the
//! model says it. Where the program says `unreachable!()`, these give `Empty`.
use crate::*;
use cbor::Cid;
use std::cmp::Ordering;

/// A node's keys and what is between them, before it is one.
type Insides = (Records, Vec<Child>);

fn is_bare_inside((items, children): &Insides) -> bool {
    items.is_empty() && children.iter().all(Child::is_empty)
}

fn open((items, children): Insides, read: Option<Block>) -> Child {
    Child::Open { items, children, read }
}

fn first<T: Clone>(one: T, rest: &[T]) -> Vec<T> {
    [std::slice::from_ref(&one), rest].concat()
}

// ---- `relink`

pub fn relink(whole: &[u8], at: usize, child: &Tree) -> Vec<u8> {
    let is_null = whole[at] == 0xf6;
    let end = if is_null { at + 1 } else { at + 41 };
    match child {
        Tree::Stored(cid) if !is_null => [&whole[..end - 36], &cid.to_bytes(), &whole[end..]].concat(),
        _ => [&whole[..at], &link_bytes(child), &whole[end..]].concat(),
    }
}

// ---- `split`

pub fn halve(key: &[u8], child: &Child) -> (Child, Child) {
    let Child::Open { items, children, read } = child else { return (Child::Empty, Child::Empty) };
    let (before, after) = halve_in(key, items, children);
    match (is_bare_inside(&before), is_bare_inside(&after)) {
        (true, true) => (Child::Empty, Child::Empty),
        (false, true) => (open(before, read.clone()), Child::Empty),
        (true, false) => (Child::Empty, open(after, read.clone())),
        (false, false) => (open(before, None), open(after, None)),
    }
}

fn halve_in(key: &[u8], items: &[(Key, Cid)], children: &[Child]) -> (Insides, Insides) {
    let Some((child, rest)) = children.split_first() else { return ((vec![], vec![]), (items.to_vec(), vec![])) };
    match items.split_first() {
        Some((it, more)) if key > it.0.as_slice() => {
            let (before, after) = halve_in(key, more, rest);
            ((first(it.clone(), &before.0), first(child.clone(), &before.1)), after)
        }
        _ => {
            let (one, other) = halve(key, child);
            ((vec![], vec![one]), (items.to_vec(), first(other, rest)))
        }
    }
}

// ---- `merge`

pub fn join(before: &Child, after: &Child) -> Child {
    match (before, after) {
        (_, Child::Empty) => before.clone(),
        (Child::Empty, _) => after.clone(),
        (Child::Open { items, children, .. }, Child::Open { items: more, children: others, .. }) => {
            open(([items.as_slice(), more].concat(), join_in(children, others)), None)
        }
        _ => Child::Empty,
    }
}

/// The last child of one node becomes one with the first of the other.
fn join_in(children: &[Child], others: &[Child]) -> Vec<Child> {
    match (children, others) {
        ([], _) => others.to_vec(),
        ([_], []) => children.to_vec(),
        ([child], [other, others @ ..]) => first(join(child, other), others),
        ([child, rest @ ..], _) => first(child.clone(), &join_in(rest, others)),
    }
}

// ---- `lift`

pub fn raise(count: usize, child: &Child) -> Child {
    if count == 0 || child.is_empty() { child.clone() } else { open((vec![], vec![raise(count - 1, child)]), None) }
}

// ---- `insert`

pub fn one_item(it: &(Key, Cid)) -> Child {
    open((vec![it.clone()], vec![Child::Empty, Child::Empty]), None)
}

pub fn enter(own: usize, layer: usize, new: &(Key, Cid), child: &Child) -> Child {
    match child {
        Child::Empty => raise(layer.saturating_sub(own), &one_item(new)),
        Child::Stored(_) => Child::Empty,
        Child::Open { items, children, .. } => open(enter_in(own, layer, new, items, children), None),
        Child::Passed { bytes, index, at, child, .. } => {
            let child = Box::new(enter(own, layer.saturating_sub(1), new, child));
            Child::Passed { bytes: bytes.clone(), cid: None, index: *index, at: *at, child }
        }
    }
}

fn enter_in(own: usize, layer: usize, new: &(Key, Cid), items: &[(Key, Cid)], children: &[Child]) -> Insides {
    let Some((child, rest)) = children.split_first() else { return (items.to_vec(), vec![]) };
    match items.split_first() {
        Some((it, more)) if new.0 > it.0 => {
            let (items, children) = enter_in(own, layer, new, more, rest);
            (first(it.clone(), &items), first(child.clone(), &children))
        }
        _ if own < layer => (items.to_vec(), first(enter(own, layer - 1, new, child), rest)),
        _ => {
            let (before, after) = halve(&new.0, child);
            (first(new.clone(), items), first(before, &first(after, rest)))
        }
    }
}

// ---- `replace`

pub fn renew(key: &[u8], value: Cid, child: &Child) -> Child {
    match child {
        Child::Empty | Child::Stored(_) => Child::Empty,
        Child::Open { items, children, .. } => open(renew_in(key, value, items, children), None),
        Child::Passed { bytes, index, at, child, .. } => {
            let child = Box::new(renew(key, value, child));
            Child::Passed { bytes: bytes.clone(), cid: None, index: *index, at: *at, child }
        }
    }
}

fn renew_in(key: &[u8], value: Cid, items: &[(Key, Cid)], children: &[Child]) -> Insides {
    let Some((child, rest)) = children.split_first() else { return (items.to_vec(), vec![]) };
    let below = || first(renew(key, value, child), rest);
    let Some((it, more)) = items.split_first() else { return (vec![], below()) };
    match key.cmp(&it.0) {
        Ordering::Less => (items.to_vec(), below()),
        Ordering::Equal => (first((it.0.clone(), value), more), children.to_vec()),
        Ordering::Greater => {
            let (items, children) = renew_in(key, value, more, rest);
            (first(it.clone(), &items), first(child.clone(), &children))
        }
    }
}

// ---- `remove`

pub fn strike(key: &[u8], child: &Child) -> Child {
    match child {
        Child::Empty | Child::Stored(_) => Child::Empty,
        Child::Open { items, children, .. } => {
            let node = strike_in(key, items, children);
            if is_bare_inside(&node) { Child::Empty } else { open(node, None) }
        }
        Child::Passed { bytes, index, at, child, .. } => {
            let child = Box::new(strike(key, child));
            Child::Passed { bytes: bytes.clone(), cid: None, index: *index, at: *at, child }
        }
    }
}

fn strike_in(key: &[u8], items: &[(Key, Cid)], children: &[Child]) -> Insides {
    let Some((child, rest)) = children.split_first() else { return (items.to_vec(), vec![]) };
    let below = || first(strike(key, child), rest);
    let Some((it, more)) = items.split_first() else { return (vec![], below()) };
    match key.cmp(&it.0) {
        Ordering::Less => (items.to_vec(), below()),
        Ordering::Equal => (more.to_vec(), join_in(std::slice::from_ref(child), rest)),
        Ordering::Greater => {
            let (items, children) = strike_in(key, more, rest);
            (first(it.clone(), &items), first(child.clone(), &children))
        }
    }
}

// ---- `write`: a node with no CID yet is written, and then those below it

pub fn stow(child: &Child) -> (Child, Vec<Block>) {
    let (bytes, below) = match child {
        Child::Empty => return (Child::Empty, vec![]),
        Child::Stored(name) | Child::Open { read: Some((name, _)), .. } | Child::Passed { cid: Some(name), .. } => {
            return (Child::Stored(*name), vec![]);
        }
        Child::Open { items, children, read: None } => {
            let below: Vec<(Child, Vec<Block>)> = children.iter().map(stow).collect();
            let it = node(items.clone(), below.iter().map(|(child, _)| shown(child)).collect());
            (blocks(&it)[0].1.clone(), below.into_iter().flat_map(|(_, blocks)| blocks).collect())
        }
        Child::Passed { bytes, cid: None, at, child, .. } => {
            let (child, below) = stow(child);
            (relink(bytes, *at, &shown(&child)), below)
        }
    };
    let name = cid_of(&bytes);
    (Child::Stored(name), [vec![(name, bytes)], below].concat())
}
