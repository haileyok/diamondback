//! Walk.
use crate::*;
use cbor::Cid;

#[derive(Clone, PartialEq)]
pub enum Step {
    Node(Block),
    Record(Key, Cid),
}

pub fn steps(it: &Tree) -> Vec<Step> {
    let mut all = vec![];
    if let Tree::Node(row) = it {
        all.push(Step::Node(block(row).clone()));
        all.extend(steps_from(0, &row.items, &row.kids));
    }
    all
}

/// Child `i` is number `2 * i`, and item `i` is one more.
fn steps_in(from: usize, to: usize, items: &[(Key, Cid)], kids: &[Tree]) -> Vec<Step> {
    let mut all = vec![];
    for n in from..to.min(items.len() + kids.len()) {
        if n % 2 == 0 {
            all.extend(steps(&kids[n / 2]));
        } else {
            all.push(Step::Record(items[n / 2].0.clone(), items[n / 2].1));
        }
    }
    all
}

pub fn steps_from(next: usize, items: &[(Key, Cid)], kids: &[Tree]) -> Vec<Step> {
    steps_in(next, usize::MAX, items, kids)
}

pub fn steps_until(next: usize, items: &[(Key, Cid)], kids: &[Tree]) -> Vec<Step> {
    steps_in(0, next, items, kids)
}

pub fn records_among(steps: &[Step]) -> Records {
    let record = |step: &Step| match step {
        Step::Record(key, value) => Some((key.clone(), *value)),
        Step::Node(_) => None,
    };
    steps.iter().filter_map(record).collect()
}

pub fn are_small(steps: &[Step]) -> bool {
    steps.iter().all(|step| !matches!(step, Step::Node((_, bytes)) if bytes.len() > 2_000_000))
}

/// A node on the way there.
#[derive(Clone, PartialEq)]
pub struct Frame {
    pub items: Records,
    pub children: Vec<Child>,
    pub next: usize,
    pub layer: usize,
}

#[derive(Clone, PartialEq)]
pub struct Walker {
    pub strict: bool,
    pub root: Option<Cid>,
    pub path: Vec<Frame>,
    pub before: Key,
}

// ---- Of a map's tree

/// The map whose tree the store has at this root, and the tree.
pub fn map_at(root: Cid) -> Option<(Records, Tree)> {
    let whole = load(root)?;
    let records = records_of(&whole);
    (are_records(&records) && tree(&records) == whole).then_some((records, whole))
}

/// What a walk has still to give, if it is one of a map's tree that the store has (`HasLeft`).
pub fn left(it: &Walker) -> Option<Vec<Step>> {
    let left = match it.root {
        Some(name) if it.path.is_empty() => steps(&map_at(name)?.1),
        Some(_) => return None,
        None => path_has(&it.path)?,
    };
    let records = records_among(&left);
    let is_low = it.path.first().is_none_or(|frame| frame.layer <= 128);
    (is_low && are_small(&left) && comes_first(&it.before, &records) && are_records(&records)).then_some(left)
}

fn path_has(path: &[Frame]) -> Option<Vec<Step>> {
    let Some((it, below)) = path.split_first() else { return Some(vec![]) };
    let kid = |child: &Child| match child {
        Child::Empty => Some(Tree::Empty),
        Child::Stored(name) if it.layer > 0 => load(*name).filter(|kid| is_whole(it.layer - 1, kid)),
        _ => None,
    };
    let kids: Vec<Tree> = it.children.iter().map(kid).collect::<Option<_>>()?;
    if below.first().is_some_and(|next| it.layer != next.layer + 1) {
        return None;
    }
    let mut left = path_has(below)?;
    left.extend(steps_from(it.next, &it.items, &kids));
    Some(left)
}

pub fn walks_on(old: Option<Vec<Step>>, new: &Walker, outcome: &Outcome<Option<Step>>) -> Option<bool> {
    let old = old?;
    Some(match outcome {
        Outcome::Done(None) => old.is_empty() && left(new) == Some(vec![]),
        Outcome::Done(Some(step)) => old.first() == Some(step) && left(new).is_some_and(|rest| rest == old[1..]),
        Outcome::NotGiven(name) => {
            matches!(old.first(), Some(Step::Node((cid, _))) if cid == name) && left(new) == Some(old)
        }
        Outcome::NoKey | Outcome::NoTree => false,
    })
}

// ---- Of any tree

/// `StepsOn`: what a step has to do with the one before it, whatever the store gave. `root` and `before` are the walk's old ones.
pub fn steps_on(root: Option<Cid>, before: &Key, new: &Walker, outcome: &Outcome<Option<Step>>) -> bool {
    match outcome {
        Outcome::Done(None) => new.root.is_none() && new.path.is_empty() && new.before == *before,
        Outcome::Done(Some(Step::Node((name, bytes)))) => {
            let is_bare = *bytes == blocks(&bare())[0].1;
            new.root.is_none() && bytes.len() <= 2_000_000 && (!is_bare || root == Some(*name)) && new.before == *before
        }
        Outcome::Done(Some(Step::Record(key, _))) => new.root.is_none() && before < key && new.before == *key,
        Outcome::NotGiven(_) | Outcome::NoTree => new.root == root && new.before == *before,
        Outcome::NoKey => false,
    }
}

// ---- Of any tree, if the walk is strict

/// `HasGiven` for walks: `given` is what it gave of the tree at `name`.
pub fn has_walked(name: Cid, it: &Walker, given: &[Step]) -> bool {
    let records = records_among(given);
    let is_at = match it.root {
        Some(root) => root == name && it.path.is_empty() && given.is_empty(),
        None if it.path.is_empty() => is_walk_of_map(name, given),
        None => path_gave(true, name, &it.path).is_some_and(|gave| gave == given),
    };
    it.strict && is_at && are_records(&records) && it.before == records.last().map_or(vec![], |(key, _)| key.clone())
}

fn is_walk_of_map(name: Cid, given: &[Step]) -> bool {
    let records = records_among(given);
    are_records(&records) && name == root(&records) && given == steps(&tree(&records))
}

/// What the walk gave from the first of these nodes on, whose CID is `name`, if they are on the way (`IsOnWay`).
fn path_gave(is_root: bool, name: Cid, path: &[Frame]) -> Option<Vec<Step>> {
    let (it, below) = path.split_first()?;
    let bytes = with(|world| world.store.get(&name).cloned())?;
    let (items, links) = decoded(&bytes)?;
    let known = if below.is_empty() { it.next.div_ceil(2) } else { it.next / 2 };
    let kid = |(i, link): (usize, &Tree)| match link {
        Tree::Stored(cid) if i < known => load(*cid),
        link => Some(link.clone()),
    };
    let kids: Vec<Tree> = links.iter().enumerate().map(kid).collect::<Option<_>>()?;
    let itself = node(items.clone(), kids.clone());
    let is_on_way = cid_of(&bytes) == name
        && it.children.iter().all(is_shown)
        && it.children.iter().map(shown).collect::<Vec<Tree>>() == links
        && it.items.len() == items.len()
        && items.iter().all(|(key, _)| is_key(key))
        && it.items.get(it.next / 2..) == items.get(it.next / 2..)
        && (is_tree_in(it.layer + 1, &itself) || is_root && items.is_empty() && links[0].is_empty());
    if !is_on_way {
        return None;
    }
    let mut given = vec![Step::Node((name, bytes))];
    let Some(next) = below.first() else {
        given.extend(steps_until(it.next, &items, &kids));
        return Some(given);
    };
    let Some(Tree::Stored(child)) = links.get(it.next / 2) else { return None };
    if it.next % 2 == 0 || it.layer != next.layer + 1 {
        return None;
    }
    given.extend(steps_until(it.next / 2 * 2, &items, &kids));
    given.extend(path_gave(false, *child, below)?);
    Some(given)
}

/// `WalksThrough`. `given` is what the walk gave before this call, and `had` whether `has_walked` said so.
pub fn walks_through(name: Cid, had: bool, given: &[Step], new: &Walker, outcome: &Outcome<Option<Step>>) -> Option<bool> {
    had.then(|| match outcome {
        Outcome::Done(None) => is_walk_of_map(name, given),
        Outcome::Done(Some(step)) => has_walked(name, new, &[given, std::slice::from_ref(step)].concat()),
        Outcome::NotGiven(_) | Outcome::NoTree => has_walked(name, new, given),
        Outcome::NoKey => false,
    })
}

pub fn differ(old: Cid, new: Cid, outcome: &Outcome<Vec<Op>>) -> Option<bool> {
    let map = |cid| map_at(cid).filter(|(_, whole)| are_small(&steps(whole)));
    let ((old, before), (new, after)) = (map(old)?, map(new)?);
    Some(match outcome {
        Outcome::Done(found) => {
            let keys: Vec<Key> = found.iter().map(|op| op.key.clone()).collect();
            are_the_difference(found, &old, &new) && are_ascending(&keys)
        }
        Outcome::NotGiven(name) => is_node_of(&before, *name) || is_node_of(&after, *name),
        Outcome::NoKey | Outcome::NoTree => false,
    })
}

// ---- Lemmas/Walk/Model: the functions of walk.rt, as the code has them. `None` stands for a panic.

#[derive(Clone, Copy, PartialEq)]
pub enum Ahead {
    Node(Cid, usize),
    Record,
    End,
}

/// The loop, which has to end.
pub fn ahead(mut it: Walker) -> Option<(Walker, Ahead)> {
    if let Some(root) = it.root {
        return Some((it, Ahead::Node(root, 255)));
    }
    loop {
        let Some(last) = it.path.last_mut() else { return Some((it, Ahead::End)) };
        if last.next % 2 == 1 {
            if last.next / 2 < last.items.len() {
                return Some((it, Ahead::Record));
            }
            it.path.pop();
            continue;
        }
        match last.children.get(last.next / 2)? {
            Child::Empty => last.next += 1,
            Child::Stored(name) => {
                let found = Ahead::Node(*name, last.layer.saturating_sub(1));
                return Some((it, found));
            }
            _ => return None,
        }
    }
}

pub fn pass(mut it: Walker) -> Walker {
    it.root = None;
    if let Some(last) = it.path.last_mut() {
        last.next += 1;
    }
    it
}

/// `Enters`: `got` is what the store has at `name`, if it gave that.
pub fn enters(walker: &Walker, name: Cid, layer: usize, got: Option<Vec<u8>>) -> (Walker, Outcome<Vec<u8>>) {
    let is_root = walker.root.is_some();
    let Some(bytes) = got else { return (walker.clone(), Outcome::NotGiven(name)) };
    let is_refused = name.codec != cbor::Codec::DagCbor || bytes.len() > 2_000_000;
    let Some((items, links)) = (if is_refused { None } else { decoded(&bytes) }) else { return (walker.clone(), Outcome::NoTree) };
    let layer = if is_root { top(&node(items.clone(), links.clone())) } else { layer };
    let is_bare = items.is_empty() && links.iter().all(Tree::is_empty);
    let is_right = if is_bare {
        is_root
    } else {
        !walker.strict || (layer > 0 || links.iter().all(Tree::is_empty)) && are_at(layer, is_root, &items)
    };
    if walker.path.len() >= 129 || !is_right {
        return (walker.clone(), Outcome::NoTree);
    }
    let children = links.iter().map(|link| if let Tree::Stored(cid) = link { Child::Stored(*cid) } else { Child::Empty }).collect();
    let mut new = pass(walker.clone());
    new.path.push(Frame { items, children, next: 0, layer });
    (new, Outcome::Done(bytes))
}

fn next_item(it: &Walker) -> Option<Option<&(Key, Cid)>> {
    it.path.last().map(|last| last.items.get(last.next / 2))
}

pub fn record_next(it: &Walker) -> Option<(Walker, Outcome<(Key, Cid)>)> {
    let Some(one) = next_item(it) else { return Some((it.clone(), Outcome::NoTree)) };
    let one = one?.clone();
    if it.before >= one.0 {
        return Some((it.clone(), Outcome::NoTree));
    }
    let mut new = it.clone();
    let last = new.path.last_mut().unwrap();
    last.items[last.next / 2].0 = vec![];
    last.next += 1;
    new.before = one.0.clone();
    Some((new, Outcome::Done(one)))
}

pub fn compare_next(one: &Walker, other: &Walker) -> Option<std::cmp::Ordering> {
    match (next_item(one), next_item(other)) {
        (Some(one), Some(other)) => Some(one?.0.cmp(&other?.0)),
        _ => Some(std::cmp::Ordering::Equal),
    }
}

/// `IsWalker`
pub fn is_walker(it: &Walker) -> bool {
    let is_frame = |frame: &Frame| {
        frame.children.iter().all(is_shown) && frame.children.len() == frame.items.len() + 1 && frame.next <= 2 * frame.items.len() + 1
    };
    it.path.iter().all(is_frame) && (it.root.is_none() || it.path.is_empty())
}

/// `HasNext`
pub fn has_next(it: &Walker) -> bool {
    it.path.last().is_none_or(|last| last.next <= 2 * last.items.len())
}

/// `IsAhead`
pub fn is_ahead(it: &Walker, ahead: Ahead) -> bool {
    let last = || it.path.last().filter(|_| it.root.is_none());
    match ahead {
        Ahead::Node(name, layer) => {
            it.root == Some(name)
                || last().is_some_and(|last| {
                    last.next % 2 == 0 && last.children.get(last.next / 2) == Some(&Child::Stored(name)) && layer == last.layer.saturating_sub(1)
                })
        }
        Ahead::Record => last().is_some_and(|last| last.next % 2 == 1 && last.next / 2 < last.items.len()),
        Ahead::End => it.root.is_none() && it.path.is_empty(),
    }
}
