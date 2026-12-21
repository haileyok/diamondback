/// What the values stand for, as `Types` says it.
pub fn items_data(items: &[Item]) -> spec::Records {
    items.iter().map(|item| (item.key.clone(), item.value)).collect()
}

pub fn child_data(child: &Child) -> spec::Child {
    match child {
        Child::Empty => spec::Child::Empty,
        Child::Stored(cid) => spec::Child::Stored(*cid),
        Child::Open(node) => node_data(node),
        Child::Passed(node) => passed_data(node),
    }
}

pub fn children_data(children: &[Child]) -> Vec<spec::Child> {
    children.iter().map(child_data).collect()
}

pub fn node_data(node: &Node) -> spec::Child {
    spec::Child::Open {
        items: items_data(&node.items),
        children: children_data(&node.children),
        read: node.read.as_ref().map(|block| (block.cid, block.bytes.clone())),
    }
}

pub fn passed_data(node: &Passed) -> spec::Child {
    spec::Child::Passed {
        bytes: node.bytes.clone(),
        cid: node.cid,
        index: node.index,
        at: node.at,
        child: Box::new(child_data(&node.child)),
    }
}

/// What the child was before a call, for the clauses about it.
pub fn before(child: &Child) -> spec::Child {
    if spec::on() { child_data(child) } else { spec::Child::Empty }
}

fn child_shown(child: &Child) -> spec::Tree {
    spec::shown(&child_data(child))
}

fn is_shown(child: &Child) -> bool {
    spec::is_shown(&child_data(child))
}

impl Child {
    pub fn is_empty(&self) -> bool {
        let result = self.is_empty_itself();
        spec::clause("Child::is_empty", || Some(result == child_data(self).is_empty()));
        result
    }
}

fn has_none(children: &[Child]) -> bool {
    children_data(children).iter().all(|child| child.is_empty())
}

impl Node {
    pub fn is_bare(&self) -> bool {
        let result = self.is_bare_itself();
        spec::clause("Node::is_bare", || Some(result == (self.items.is_empty() && has_none(&self.children))));
        result
    }
}

pub fn no_child(children: &[Child]) -> bool {
    let result = no_child_itself(children);
    spec::clause("node::no_child", || Some(result == has_none(children)));
    result
}

pub fn alone(item: Item) -> Child {
    let (key, value) = (item.key.clone(), item.value);
    let result = alone_itself(item);
    if spec::on() {
        let child = child_data(&result);
        spec::clause("node::alone", || Some(spec::shows(spec::Kept::Held, &child) == Some(spec::alone(&key, value))));
        spec::clause("node::alone whole", || Some([b"", key.as_slice(), b"~"].iter().all(|key| spec::is_open_to(key, &child))));
        spec::clause("node::alone within", || Some(spec::is_within(0, &child)));
        spec::clause("node::alone does", || Some(child == spec::one_item(&(key, value))));
    }
    result
}

/// `Reads`: `is` is what the bytes begin with, and how long that is.
fn reads<T: PartialEq>(bytes: &[u8], is: Option<(T, usize)>, found: Option<(T, &[u8])>) -> Option<bool> {
    Some(match (is, found) {
        (None, None) => true,
        (Some((it, len)), Some((found, rest))) => it == found && bytes[len..] == *rest,
        _ => false,
    })
}

fn read_head(bytes: &[u8], major: u8) -> Option<(usize, &[u8])> {
    let result = read_head_itself(bytes, major);
    spec::clause("node::read_head", || {
        reads(bytes, spec::first_head(major, bytes).map(|(n, len)| (n as usize, len)), result)
    });
    result
}

fn read_link(bytes: &[u8]) -> Option<(Cid, &[u8])> {
    let result = read_link_itself(bytes);
    spec::clause("node::read_link", || reads(bytes, spec::first_link(bytes).map(|cid| (cid, 41)), result));
    result
}

fn read_child(bytes: &[u8]) -> Option<(Child, &[u8])> {
    let result = read_child_itself(bytes);
    spec::clause("node::read_child", || {
        let is = spec::first_child(bytes).map(|child| (child.clone(), spec::link_bytes(&child).len()));
        reads(bytes, is, result.as_ref().map(|(child, rest)| (child_shown(child), *rest)))
    });
    spec::clause("node::read_child shown", || result.as_ref().map(|(child, _)| is_shown(child)));
    result
}

fn read_start(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let result = read_start_itself(bytes);
    spec::clause("node::read_start", || {
        Some(match result {
            Some((count, rest)) => {
                bytes == [b"\xa2\x61e", spec::head(4, count as u64).as_slice(), rest].concat() && count * LEAST_ENTRY <= rest.len()
            }
            None => {
                let head = bytes.strip_prefix(b"\xa2\x61e").and_then(|bytes| Some((bytes.len(), spec::first_head(4, bytes)?)));
                head.is_none_or(|(left, (count, len))| ((left - len) as u128) < count as u128 * LEAST_ENTRY as u128)
            }
        })
    });
    result
}

fn read_entry<'a>(bytes: &'a [u8], before: &[u8]) -> Option<(Entry<'a>, &'a [u8])> {
    let result = read_entry_itself(bytes, before);
    spec::clause("node::read_entry", || {
        let is = spec::first_entry(before, bytes).map(|(key, value, after, len)| ((key, value, after), len));
        let found = result.as_ref().map(|(entry, rest)| {
            let key = [&before[..entry.prefix], entry.rest].concat();
            ((key, entry.value, child_shown(&entry.child)), *rest)
        });
        reads(bytes, is, found)
    });
    spec::clause("node::read_entry left", || {
        let (entry, after) = result.as_ref()?;
        let value = [b"\x61v".as_slice(), &spec::encoded(&cbor::Value::Link(entry.value))].concat();
        let end = [&spec::link_bytes(&child_shown(&entry.child)), &value, *after].concat();
        Some(entry.prefix <= before.len() && is_shown(&entry.child) && bytes[bytes.len() - entry.left..] == end)
    });
    result
}

fn read_end(bytes: &[u8]) -> Option<Child> {
    let result = read_end_itself(bytes);
    spec::clause("node::read_end", || {
        let end = |child: &spec::Tree| [b"\x61l".as_slice(), &spec::link_bytes(child)].concat();
        let is = bytes.get(2..).and_then(spec::first_child).filter(|child| end(child) == bytes);
        Some(is == result.as_ref().map(child_shown))
    });
    spec::clause("node::read_end shown", || result.as_ref().map(is_shown));
    result
}

fn follows(before: &[u8], prefix: usize, rest: &[u8]) -> bool {
    let result = follows_itself(before, prefix, rest);
    spec::clause("node::follows", || {
        let is = before.get(..prefix).is_some_and(|start| {
            let key = [start, rest].concat();
            spec::shared(before, &key) == prefix && spec::is_next(before, &key)
        });
        Some(result == is)
    });
    result
}

fn write_child(child: &Child, out: &mut Vec<u8>) {
    spec::clause("node::write_child requires", || Some(is_shown(child)));
    let old = if spec::on() { out.clone() } else { Vec::new() };
    write_child_itself(child, out);
    spec::clause("node::write_child", || Some(spec::added(&old, out) == Some(&spec::link_bytes(&child_shown(child)))));
}

pub fn encode(items: &[Item], children: &[Child]) -> Vec<u8> {
    spec::clause("node::encode requires fits", || Some(children.len() == items.len() + 1));
    spec::clause("node::encode requires shown", || Some(children.iter().all(is_shown)));
    let result = encode_itself(items, children);
    spec::clause("node::encode", || {
        let it = spec::node(items_data(items), children.iter().map(child_shown).collect());
        Some(spec::blocks(&it)[0].1 == result)
    });
    result
}

pub fn relink(bytes: Vec<u8>, at: usize, child: &Child) -> Vec<u8> {
    let old = if spec::on() { bytes.clone() } else { Vec::new() };
    spec::clause("node::relink requires shown", || Some(is_shown(child)));
    spec::clause("node::relink requires there", || Some(spec::has_link_at(&bytes, at)));
    let result = relink_itself(bytes, at, child);
    spec::clause("node::relink", || {
        let (items, mut kids) = spec::decoded(&old)?;
        let index = (0..kids.len()).find(|&index| spec::is_link_at(&items, &kids, index, at))?;
        kids[index] = child_shown(child);
        Some(spec::blocks(&spec::node(items, kids))[0].1 == result)
    });
    spec::clause("node::relink does", || Some(result == spec::relink(&old, at, &child_shown(child))));
    result
}

pub fn decode(bytes: &[u8]) -> Option<(Vec<Item>, Vec<Child>)> {
    let result = decode_itself(bytes);
    spec::clause("node::decode", || {
        let found = result.as_ref().map(|(items, children)| (items_data(items), children_data(children)));
        Some(spec::is_decoded(bytes, found.as_ref().map(|(items, children)| (items, children.as_slice()))))
    });
    result
}

pub fn locate(bytes: &[u8], key: &[u8]) -> Option<Place> {
    let result = locate_itself(bytes, key);
    spec::clause("node::locate", || {
        let (place, (items, kids)) = match (&result, spec::decoded(bytes)) {
            (Some(place), Some(node)) => (place, node),
            (None, None) => return Some(true),
            _ => return Some(false),
        };
        let (index, found) = spec::place_in(key, &items);
        Some(
            place.index == index
                && child_shown(&place.child) == kids[index]
                && is_shown(&place.child)
                && spec::is_link_at(&items, &kids, index, place.at)
                && place.is_between == (!items.is_empty() && !found),
        )
    });
    result
}

pub fn first_key(bytes: &[u8]) -> Option<&[u8]> {
    let result = first_key_itself(bytes);
    spec::clause("node::first_key", || {
        let (items, _) = spec::decoded(bytes)?;
        Some(items.first().map(|(key, _)| key.as_slice()) == result)
    });
    result
}

/// The value that stands for this one.
pub fn child_of(it: &spec::Child) -> Child {
    match it {
        spec::Child::Empty => Child::Empty,
        spec::Child::Stored(cid) => Child::Stored(*cid),
        spec::Child::Open { items, children, read } => Child::Open(Box::new(Node {
            items: items.iter().map(|(key, value)| Item { key: key.clone(), value: *value }).collect(),
            children: children.iter().map(child_of).collect(),
            read: read.as_ref().map(|(cid, bytes)| Block { cid: *cid, bytes: bytes.clone() }),
        })),
        spec::Child::Passed { bytes, cid, index, at, child } => {
            Child::Passed(Box::new(Passed { bytes: bytes.clone(), cid: *cid, index: *index, at: *at, child: child_of(child) }))
        }
    }
}

/// Calls what reads a block. The nodes above it don't matter to these.
pub fn read_all(bytes: &[u8], key: &[u8]) {
    decode(bytes);
    locate(bytes, key);
    first_key(bytes);
}
