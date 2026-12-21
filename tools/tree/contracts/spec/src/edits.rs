//! Edits and Covering. `None`: a node is needed of which only the CID is known.
use crate::{Key, Records, Row, Tree, bare, cid, layer, node};
use cbor::Cid;

/// The first key that isn't before this one, and whether it is this one.
pub fn place_in(key: &[u8], items: &[(Key, Cid)]) -> (usize, bool) {
    let index = items.iter().take_while(|(one, _)| one.as_slice() < key).count();
    (index, items.get(index).is_some_and(|(one, _)| one == key))
}

pub fn tidy(items: Records, kids: Vec<Tree>) -> Tree {
    if items.is_empty() && kids[0].is_empty() { Tree::Empty } else { node(items, kids) }
}

fn with_kid(row: &Row, index: usize, kid: Tree) -> (Records, Vec<Tree>) {
    let mut kids = row.kids.clone();
    kids[index] = kid;
    (row.items.clone(), kids)
}

pub fn get(key: &[u8], it: &Tree) -> Option<Option<Cid>> {
    match it {
        Tree::Empty => Some(None),
        Tree::Stored(_) => None,
        Tree::Node(row) => match place_in(key, &row.items) {
            (index, true) => Some(Some(row.items[index].1)),
            (index, false) => get(key, &row.kids[index]),
        },
    }
}

pub fn split(key: &[u8], it: &Tree) -> Option<(Tree, Tree)> {
    let row = match it {
        Tree::Empty => return Some((Tree::Empty, Tree::Empty)),
        Tree::Stored(_) => return None,
        Tree::Node(row) => row,
    };
    let (index, _) = place_in(key, &row.items);
    let (before, after) = split(key, &row.kids[index])?;
    let first = [&row.kids[..index], &[before]].concat();
    let second = [&[after], &row.kids[index + 1..]].concat();
    Some((tidy(row.items[..index].to_vec(), first), tidy(row.items[index..].to_vec(), second)))
}

pub fn merge(before: &Tree, after: &Tree) -> Option<Tree> {
    match (before, after) {
        (Tree::Empty, after) => Some(after.clone()),
        (before, Tree::Empty) => Some(before.clone()),
        (Tree::Node(one), Tree::Node(other)) => {
            let (last, first) = one.kids.split_last()?;
            let middle = merge(last, &other.kids[0])?;
            Some(node([one.items.as_slice(), &other.items].concat(), [first, &[middle], &other.kids[1..]].concat()))
        }
        _ => None,
    }
}

pub fn alone(key: &[u8], value: Cid) -> Tree {
    node(vec![(key.to_vec(), value)], vec![Tree::Empty, Tree::Empty])
}

pub fn lift(count: usize, it: &Tree) -> Tree {
    let mut it = it.clone();
    if !it.is_empty() {
        for _ in 0..count {
            it = node(vec![], vec![it]);
        }
    }
    it
}

pub fn insert(at: usize, key: &[u8], value: Cid, it: &Tree) -> Option<Tree> {
    let row = match it {
        Tree::Empty => return Some(lift(at.saturating_sub(layer(key)), &alone(key, value))),
        Tree::Stored(_) => return None,
        Tree::Node(row) => row,
    };
    let (index, found) = place_in(key, &row.items);
    if found {
        return None;
    }
    if layer(key) != at {
        let (items, kids) = with_kid(row, index, insert(at.saturating_sub(1), key, value, &row.kids[index])?);
        return Some(node(items, kids));
    }
    let (before, after) = split(key, &row.kids[index])?;
    let (mut items, mut kids) = with_kid(row, index, before);
    items.insert(index, (key.to_vec(), value));
    kids.insert(index + 1, after);
    Some(node(items, kids))
}

pub fn top(it: &Tree) -> usize {
    match it {
        Tree::Node(row) => row.items.first().map_or(0, |(key, _)| layer(key)),
        _ => 0,
    }
}

pub fn replace(key: &[u8], value: Cid, it: &Tree) -> Option<Tree> {
    let Tree::Node(row) = it else { return None };
    let (index, found) = place_in(key, &row.items);
    if found {
        let mut items = row.items.clone();
        items[index].1 = value;
        return Some(node(items, row.kids.clone()));
    }
    let (items, kids) = with_kid(row, index, replace(key, value, &row.kids[index])?);
    Some(node(items, kids))
}

pub fn take_out(key: &[u8], it: &Tree) -> Option<Tree> {
    let Tree::Node(row) = it else { return None };
    let (index, found) = place_in(key, &row.items);
    if !found {
        let (items, kids) = with_kid(row, index, take_out(key, &row.kids[index])?);
        return Some(tidy(items, kids));
    }
    let (mut items, mut kids) = with_kid(row, index, merge(&row.kids[index], &row.kids[index + 1])?);
    items.remove(index);
    kids.remove(index + 1);
    Some(tidy(items, kids))
}

pub fn trim(it: &Tree) -> Option<Tree> {
    match it {
        Tree::Empty => Some(bare()),
        Tree::Stored(_) => None,
        Tree::Node(row) if row.items.is_empty() => trim(&row.kids[0]),
        Tree::Node(_) => Some(it.clone()),
    }
}

// ---- Covering

pub fn shut(it: &Tree) -> Tree {
    match it {
        Tree::Node(row) => Tree::Stored(cid(row)),
        it => it.clone(),
    }
}

/// The nodes on the way to a key.
pub fn way(key: &[u8], it: &Tree) -> Tree {
    let Tree::Node(row) = it else { return it.clone() };
    let (index, found) = place_in(key, &row.items);
    let kid = |(i, kid)| if i == index && !found { way(key, kid) } else { shut(kid) };
    node(row.items.clone(), row.kids.iter().enumerate().map(kid).collect())
}

fn is_in_span(low: Option<&[u8]>, high: Option<&[u8]>, key: &[u8]) -> bool {
    low.is_none_or(|low| low <= key) && high.is_none_or(|high| key <= high)
}

pub fn are_in_span(low: Option<&[u8]>, high: Option<&[u8]>, keys: &[Key]) -> bool {
    keys.iter().all(|key| is_in_span(low, high, key))
}

/// The node itself, and those below it whose span has one of the keys.
pub fn cover_here(low: Option<&[u8]>, high: Option<&[u8]>, keys: &[Key], it: &Tree) -> Tree {
    let Tree::Node(row) = it else { return it.clone() };
    let kid = |(i, kid): (usize, &Tree)| {
        let low = if i == 0 { low } else { Some(row.items[i - 1].0.as_slice()) };
        let high = row.items.get(i).map_or(high, |(key, _)| Some(key));
        let touches = keys.iter().any(|key| is_in_span(low, high, key));
        if touches { cover_here(low, high, keys, kid) } else { shut(kid) }
    };
    node(row.items.clone(), row.kids.iter().enumerate().map(kid).collect())
}

pub fn cover(keys: &[Key], it: &Tree) -> Tree {
    cover_here(None, None, keys, it)
}

/// What a batch or a diff says of a key: its value before, and after.
#[derive(Clone, PartialEq, Debug)]
pub struct Op {
    pub key: Key,
    pub prev: Option<Cid>,
    pub cid: Option<Cid>,
}

/// `AreTheDifference`
pub fn are_the_difference(ops: &[Op], old: &[(Key, Cid)], new: &[(Key, Cid)]) -> bool {
    let mut keys: Vec<&Key> = old.iter().chain(new).map(|(key, _)| key).collect();
    keys.sort();
    keys.dedup();
    let mut found: Vec<Op> = ops.to_vec();
    found.sort_by(|one, other| one.key.cmp(&other.key));
    let op = |key: &Key| Op { key: key.clone(), prev: crate::find(key, old), cid: crate::find(key, new) };
    found == keys.into_iter().map(op).filter(|op| op.prev != op.cid).collect::<Vec<Op>>()
}

pub fn are_sorted_keys(keys: &[Key]) -> bool {
    keys.windows(2).all(|two| two[0] <= two[1])
}

pub fn are_ascending(keys: &[Key]) -> bool {
    keys.windows(2).all(|two| two[0] < two[1])
}

pub fn count_before(key: &[u8], keys: &[Key]) -> usize {
    keys.iter().take_while(|one| one.as_slice() < key).count()
}

pub fn starts_with(key: &[u8], keys: &[Key]) -> bool {
    keys.first().is_some_and(|one| one == key)
}
