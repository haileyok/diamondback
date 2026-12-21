//! Memory and Steps: what is in memory, and what the functions of `mst` promise of it.
use crate::*;
use cbor::Cid;

#[derive(Clone, PartialEq)]
pub enum Child {
    Empty,
    Stored(Cid),
    Open { items: Records, children: Vec<Child>, read: Option<Block> },
    Passed { bytes: Vec<u8>, cid: Option<Cid>, index: usize, at: usize, child: Box<Child> },
}

impl Child {
    pub fn is_empty(&self) -> bool {
        matches!(self, Child::Empty)
    }
}

/// The program's `Tree`.
#[derive(Clone, PartialEq)]
pub struct Loaded {
    pub root: Child,
    pub layer: usize,
}

/// What the block that a node was read from has to do with it, unless it changed since then: `Any`, or `IsHeld`.
#[derive(Clone, Copy, PartialEq)]
pub enum Kept {
    Any,
    Held,
}

impl Kept {
    fn is(self, name: Cid, bytes: &[u8], it: &Tree) -> bool {
        let Tree::Node(row) = it else { return false };
        let is_block = || (name, bytes) == (cid(row), block(row).1.as_slice());
        self == Kept::Any || is_block() && is_held(it)
    }
}

/// The tree that `child` shows. There is at most one.
pub fn shows(kept: Kept, child: &Child) -> Option<Tree> {
    match child {
        Child::Empty => Some(Tree::Empty),
        Child::Stored(cid) => Some(Tree::Stored(*cid)),
        Child::Open { items, children, read } => {
            let kids: Vec<Tree> = children.iter().map(|child| shows(kept, child)).collect::<Option<_>>()?;
            if kids.len() != items.len() + 1 {
                return None;
            }
            let it = node(items.clone(), kids);
            read.as_ref().is_none_or(|(name, bytes)| kept.is(*name, bytes, &it)).then_some(it)
        }
        Child::Passed { bytes, cid: name, index, at, child } => {
            let under = shows(kept, child)?;
            let (items, kids) = decoded(bytes)?;
            if items.is_empty() || *index > items.len() || !is_link_at(&items, &kids, *index, *at) {
                return None;
            }
            let mut now = kids;
            now[*index] = under;
            let it = node(items, now);
            name.is_none_or(|name| kept.is(name, bytes, &it)).then_some(it)
        }
    }
}

/// The nodes that changed since they were read, or were made since.
pub fn changed(child: &Child, it: &Tree) -> Vec<Block> {
    let Tree::Node(row) = it else { return vec![] };
    match child {
        Child::Open { children, read: None, .. } => {
            let mut all = vec![block(row).clone()];
            children.iter().zip(&row.kids).for_each(|(child, kid)| all.extend(changed(child, kid)));
            all
        }
        Child::Passed { cid: None, index, child, .. } => {
            let below = changed(child, row.kids.get(*index).unwrap_or(&Tree::Empty));
            [vec![block(row).clone()], below].concat()
        }
        _ => vec![],
    }
}

pub fn is_unchanged(child: &Child) -> bool {
    match child {
        Child::Empty | Child::Stored(_) => true,
        Child::Open { children, read, .. } => read.is_some() && children.iter().all(is_unchanged),
        Child::Passed { cid, child, .. } => cid.is_some() && is_unchanged(child),
    }
}

/// `IsClean`: no node below one that is still its block changed.
pub fn is_clean(child: &Child) -> bool {
    match child {
        Child::Open { children, read: None, .. } => children.iter().all(is_clean),
        Child::Passed { cid: None, child, .. } => is_clean(child),
        _ => is_unchanged(child),
    }
}

pub fn is_no_deeper(layer: usize, child: &Child) -> bool {
    match child {
        Child::Empty | Child::Stored(_) => true,
        Child::Open { children, .. } if layer == 0 => children.iter().all(Child::is_empty),
        Child::Open { children, .. } => children.iter().all(|child| is_no_deeper(layer - 1, child)),
        Child::Passed { child, .. } => layer > 0 && is_no_deeper(layer - 1, child),
    }
}

/// The lowest layer that it can stand at. What holds for that one holds for all.
pub fn depth(child: &Child) -> usize {
    match child {
        Child::Empty | Child::Stored(_) => 0,
        Child::Open { children, .. } => children.iter().map(|child| if child.is_empty() { 0 } else { 1 + depth(child) }).max().unwrap_or(0),
        Child::Passed { child, .. } => 1 + depth(child),
    }
}

pub fn is_within(layer: usize, child: &Child) -> bool {
    is_no_deeper(layer, child) && shows(Kept::Any, child).is_some()
}

/// Whatever layer all of the first are within, the others are too.
pub fn stays_within(before: &[&Child], after: &[&Child]) -> Option<bool> {
    let layer = before.iter().map(|child| depth(child)).max()?;
    before.iter().all(|child| is_within(layer, child)).then(|| after.iter().all(|child| is_within(layer, child)))
}

// ---- Of a map's tree

/// The map that it holds, if it holds any with the store at hand (`IsTreeOf`).
pub fn records_in(it: &Loaded) -> Option<Records> {
    let shown = shows(Kept::Held, &it.root)?;
    let whole = expand(&shown)?;
    let records = records_of(&whole);
    let is_layer = matches!(it.root, Child::Stored(_)) || it.layer == top(&shown);
    (is_layer && is_clean(&it.root) && are_records(&records) && tree(&records) == whole).then_some(records)
}

pub fn is_tree_of(it: &Loaded, records: &Records) -> bool {
    records_in(it).as_ref() == Some(records)
}

/// `Rests`: it is still the same map's, and the same nodes of it count as changed.
pub fn rests(old: &Loaded, new: &Loaded) -> Option<bool> {
    let records = records_in(old)?;
    let of = |it: &Loaded| Some(changed(&it.root, &shows(Kept::Held, &it.root)?));
    Some(is_tree_of(new, &records) && of(old) == of(new))
}

#[derive(Clone, PartialEq)]
pub enum Outcome<A> {
    Done(A),
    NoKey,
    NotGiven(Cid),
    NoTree,
}

impl<A> Outcome<A> {
    pub fn ended(&self) -> Outcome<()> {
        match self {
            Outcome::Done(_) => Outcome::Done(()),
            Outcome::NoKey => Outcome::NoKey,
            Outcome::NotGiven(cid) => Outcome::NotGiven(*cid),
            Outcome::NoTree => Outcome::NoTree,
        }
    }
}

pub fn is_node_of(it: &Tree, name: Cid) -> bool {
    blocks(it).iter().any(|(cid, _)| *cid == name)
}

pub fn gets(key: &[u8], old: &Loaded, new: &Loaded, outcome: &Outcome<Option<Cid>>) -> Option<bool> {
    let records = records_in(old)?;
    let is_right = match outcome {
        Outcome::Done(found) => *found == find(key, &records),
        Outcome::NotGiven(name) => is_node_of(&tree(&records), *name),
        Outcome::NoKey | Outcome::NoTree => false,
    };
    Some(is_right && is_tree_of(new, &records))
}

pub fn changes(key: &[u8], value: Option<Cid>, old: &Loaded, new: &Loaded, outcome: &Outcome<Option<Cid>>) -> Option<bool> {
    let records = records_in(old)?;
    Some(match outcome {
        Outcome::Done(found) => {
            let now = change(key, value, &records);
            *found == find(key, &records) && are_records(&now) && is_tree_of(new, &now)
        }
        Outcome::NoKey => value.is_some() && !is_key(key) && is_tree_of(new, &records),
        Outcome::NotGiven(name) => is_node_of(&tree(&records), *name) && is_tree_of(new, &records),
        Outcome::NoTree => false,
    })
}

pub fn finishes(old: &Loaded, new: &Loaded, added: &[Block], result: Cid) -> Option<bool> {
    let records = records_in(old)?;
    let shown = shows(Kept::Held, &old.root)?;
    let whole = blocks(&tree(&records));
    Some(
        result == root(&records)
            && new.root == Child::Stored(result)
            && added == changed(&old.root, &shown)
            && whole.iter().all(|one| has_block(&one.0, &one.1) || added.contains(one)),
    )
}

pub fn gives(wanted: impl Fn(&Tree) -> Tree, old: &Loaded, new: &Loaded, added: &[Block], outcome: &Outcome<()>) -> Option<bool> {
    let records = records_in(old)?;
    let whole = tree(&records);
    let is_right = match outcome {
        Outcome::Done(()) => has_given(wanted, &new.root, added, &whole),
        Outcome::NotGiven(name) => is_node_of(&whole, *name),
        Outcome::NoKey | Outcome::NoTree => false,
    };
    Some(is_right && is_tree_of(new, &records))
}

// ---- Steps

pub fn is_shown(child: &Child) -> bool {
    matches!(child, Child::Empty | Child::Stored(_))
}

/// What a child's link says of it.
pub fn shown(child: &Child) -> Tree {
    match child {
        Child::Stored(cid) => Tree::Stored(*cid),
        _ => Tree::Empty,
    }
}

/// `IsDecoded`
pub fn is_decoded(bytes: &[u8], found: Option<(&Records, &[Child])>) -> bool {
    match (decoded(bytes), found) {
        (None, None) => true,
        (Some((items, kids)), Some((found, children))) => {
            let shown: Option<Vec<Tree>> = children.iter().map(|child| shows(Kept::Any, child)).collect();
            items == *found && shown == Some(kids)
        }
        _ => false,
    }
}

pub fn are_at(at: usize, is_root: bool, items: &[(Key, Cid)]) -> bool {
    items.iter().enumerate().all(|(i, (key, _))| is_key(key) && (is_root && i == 0 || layer(key) == at))
}

pub fn has_link_at(bytes: &[u8], at: usize) -> bool {
    decoded(bytes).is_some_and(|(items, kids)| (0..kids.len()).any(|index| is_link_at(&items, &kids, index, at)))
}

/// `LeadsTo`: a node with this block has keys, but not this one, whose place is at the index.
pub fn leads_to(key: &[u8], index: usize, bytes: &[u8]) -> bool {
    decoded(bytes).is_some_and(|(items, _)| !items.is_empty() && place_in(key, &items) == (index, false))
}

pub fn is_near(own: usize, key: &[u8], layer: usize, child: &Child) -> bool {
    match child {
        Child::Empty | Child::Open { .. } => true,
        Child::Stored(_) => false,
        Child::Passed { bytes, index, .. } => own < layer && leads_to(key, *index, bytes),
    }
}

pub fn leads_to_all(keys: &[Key], child: &Child) -> bool {
    matches!(child, Child::Passed { bytes, index, .. } if keys.iter().all(|key| leads_to(key, *index, bytes)))
}

/// Where the way to a key goes on from an open node: the child, or that the node has the key.
fn next<'a>(key: &[u8], items: &Records, children: &'a [Child]) -> Option<(&'a Child, bool)> {
    let (index, found) = place_in(key, items);
    Some((children.get(index)?, found))
}

pub fn is_open_to(key: &[u8], child: &Child) -> bool {
    match child {
        Child::Empty => true,
        Child::Stored(_) | Child::Passed { .. } => false,
        Child::Open { items, children, .. } => next(key, items, children).is_some_and(|(child, _)| is_open_to(key, child)),
    }
}

pub fn is_ready_for(own: usize, key: &[u8], layer: usize, child: &Child) -> bool {
    match child {
        Child::Empty => true,
        Child::Stored(_) => false,
        Child::Open { items, children, .. } => match next(key, items, children) {
            None | Some((_, true)) => false,
            Some((child, false)) if own < layer => is_ready_for(own, key, layer - 1, child),
            Some((child, false)) => is_open_to(key, child),
        },
        Child::Passed { bytes, index, child, .. } => {
            own < layer && leads_to(key, *index, bytes) && is_ready_for(own, key, layer - 1, child)
        }
    }
}

pub fn has_key(key: &[u8], child: &Child) -> bool {
    match child {
        Child::Empty | Child::Stored(_) => false,
        Child::Open { items, children, .. } => next(key, items, children).is_some_and(|(child, found)| found || has_key(key, child)),
        Child::Passed { bytes, index, child, .. } => leads_to(key, *index, bytes) && has_key(key, child),
    }
}

pub fn is_seam_open(before: &Child, after: &Child) -> bool {
    match (before, after) {
        (Child::Empty, _) | (_, Child::Empty) => true,
        (Child::Open { children, .. }, Child::Open { children: others, .. }) => match (children.last(), others.first()) {
            (Some(before), Some(after)) => is_seam_open(before, after),
            _ => false,
        },
        _ => false,
    }
}

pub fn is_open_at_top(child: &Child) -> bool {
    match child {
        Child::Empty | Child::Passed { .. } => true,
        Child::Stored(_) => false,
        Child::Open { items, children, .. } => !items.is_empty() || children.first().is_some_and(is_open_at_top),
    }
}

pub fn can_be_one(before: &Child, after: &Child) -> bool {
    if before.is_empty() {
        is_open_at_top(after)
    } else if after.is_empty() {
        is_open_at_top(before)
    } else {
        is_seam_open(before, after)
    }
}

pub fn can_be_removed(key: &[u8], child: &Child) -> bool {
    match child {
        Child::Empty | Child::Stored(_) => false,
        Child::Open { items, children, .. } => {
            let (index, found) = place_in(key, items);
            if found {
                index + 1 < children.len() && can_be_one(&children[index], &children[index + 1])
            } else {
                index < children.len() && can_be_removed(key, &children[index])
            }
        }
        Child::Passed { bytes, index, child, .. } => leads_to(key, *index, bytes) && can_be_removed(key, child),
    }
}

/// `IsEdited`: what `after` shows is what the edit makes of what `before` shows, if that has a tree's shape.
pub fn is_edited(edit: impl Fn(&Tree) -> Option<Tree>, before: &Child, after: &Child) -> Option<bool> {
    let it = shows(Kept::Held, before)?;
    if !has_layers(&it) {
        return None;
    }
    let new = edit(&it)?;
    Some(shows(Kept::Held, after) == Some(new))
}

/// `IsTreeIn` for some number of layers.
pub fn has_layers(it: &Tree) -> bool {
    fn first(it: &Tree) -> Option<usize> {
        let Tree::Node(row) = it else { return None };
        match row.items.first() {
            Some((key, _)) => Some(layer(key)),
            None => first(&row.kids[0]).map(|below| below + 1),
        }
    }
    // Below nodes without keys there may be one of which only the CID is known, and that has some layer.
    is_tree_in(first(it).map_or(200, |at| at + 1), it)
}

// ---- Reading

/// The whole tree that has the part in memory, if there is one (`Stands`).
pub fn stands(child: &Child) -> Option<Tree> {
    expand(&shows(Kept::Held, child)?).filter(|_| is_clean(child))
}

/// `StillStands`: the same whole tree, and the same nodes of it changed. `None`: there was no whole tree.
pub fn still_stands(before: &Child, after: &Child) -> Option<(Tree, bool)> {
    let whole = stands(before)?;
    let old = shows(Kept::Held, before)?;
    let is_same = shows(Kept::Held, after)
        .is_some_and(|new| stands(after).as_ref() == Some(&whole) && changed(after, &new) == changed(before, &old));
    Some((whole, is_same))
}

pub fn is_whole(layer: usize, it: &Tree) -> bool {
    is_known(it) && is_tree_in(layer + 1, it) && are_records(&records_of(it))
}

pub fn is_no_fault(it: &Tree, outcome: &Outcome<()>) -> bool {
    match outcome {
        Outcome::Done(()) => true,
        Outcome::NotGiven(name) => is_node_of(it, *name),
        Outcome::NoKey | Outcome::NoTree => false,
    }
}

pub fn reads_more(layer: usize, before: &Child, after: &Child, outcome: &Outcome<()>) -> Option<bool> {
    let (it, is_same) = still_stands(before, after)?;
    let is_bare_root = is_there(before) && it == bare();
    Some(is_same && (!is_whole(layer, &it) && !is_bare_root || is_no_fault(&it, outcome)))
}

pub fn is_parsed(cid: Cid, bytes: &[u8], it: &Child) -> bool {
    let Child::Open { items, children, read: Some((name, held)) } = it else { return false };
    *name == cid && held == bytes && is_decoded(bytes, Some((items, children)))
}

/// `IsRead`: a node's block, and if the store has the node, the child shows it.
pub fn is_read(cid: Cid, bytes: &[u8], child: &Child) -> bool {
    let Some((items, kids)) = decoded(bytes) else { return false };
    let it = node(items, kids);
    cid != cid_of(bytes) || !is_held(&it) || shows(Kept::Held, child) == Some(it)
}

pub fn is_there(child: &Child) -> bool {
    !matches!(child, Child::Stored(_))
}

// ---- Giving blocks

pub fn own_block(child: &Child) -> Vec<Block> {
    match child {
        Child::Open { read: Some(read), .. } => vec![read.clone()],
        Child::Passed { bytes, cid: Some(cid), .. } => vec![(*cid, bytes.clone())],
        _ => vec![],
    }
}

/// `HasGiven`: what was added has all of the wanted part of the tree but for the nodes that changed, each once.
pub fn has_given(wanted: impl Fn(&Tree) -> Tree, child: &Child, added: &[Block], it: &Tree) -> bool {
    let Some(part) = shows(Kept::Held, child) else { return false };
    let all = blocks(&wanted(it));
    let part_wanted = wanted(&part);
    stands(child).as_ref() == Some(it)
        && blocks(&part_wanted) == all
        && is_perm(all, [added, &changed(child, &part_wanted)].concat())
}

pub fn gives_of(wanted: impl Fn(&Tree) -> Tree, before: &Child, after: &Child, added: &[Block], outcome: &Outcome<()>) -> Option<bool> {
    let it = stands(before)?;
    if !are_records(&records_of(&it)) {
        return None;
    }
    Some(!matches!(outcome, Outcome::Done(())) || has_given(wanted, after, added, &it))
}

/// What was added to a list, if the rest of it is still the same.
pub fn added<'a, T: PartialEq>(old: &[T], new: &'a [T]) -> Option<&'a [T]> {
    new.starts_with(old).then(|| &new[old.len()..])
}
