use crate::node::{before, child_data, items_data};
use spec::Kept;

pub fn find(items: &[Item], key: &[u8]) -> (usize, bool) {
    let result = find_itself(items, key);
    spec::clause("edit::find", || Some(result == spec::place_in(key, &items_data(items))));
    result
}

pub fn split(child: Child, key: &[u8]) -> (Child, Child) {
    let old = before(&child);
    spec::clause("edit::split requires", || Some(spec::is_open_to(key, &old)));
    let result = split_itself(child, key);
    if spec::on() {
        let new = (child_data(&result.0), child_data(&result.1));
        spec::clause("edit::split", || {
            let it = spec::shows(Kept::Held, &old).filter(spec::has_layers)?;
            let halves = spec::split(key, &it)?;
            Some(spec::shows(Kept::Held, &new.0) == Some(halves.0) && spec::shows(Kept::Held, &new.1) == Some(halves.1))
        });
        spec::clause("edit::split within", || spec::stays_within(&[&old], &[&new.0, &new.1]));
        spec::clause("edit::split does", || Some(new == spec::halve(key, &old)));
    }
    result
}

fn take_last(children: &mut Vec<Child>) -> Child {
    let old: Vec<spec::Child> = children.iter().map(before).collect();
    let result = take_last_itself(children);
    spec::clause("edit::take_last", || {
        let mut new: Vec<spec::Child> = children.iter().map(child_data).collect();
        new.push(child_data(&result));
        (!old.is_empty()).then(|| old == new)
    });
    result
}

pub fn merge(before: Child, after: Child) -> Child {
    let (one, other) = (crate::node::before(&before), crate::node::before(&after));
    spec::clause("edit::merge requires", || Some(spec::is_seam_open(&one, &other)));
    let result = merge_itself(before, after);
    if spec::on() {
        let new = child_data(&result);
        spec::clause("edit::merge", || {
            let it = spec::merge(&spec::shows(Kept::Held, &one)?, &spec::shows(Kept::Held, &other)?)?;
            Some(spec::shows(Kept::Held, &new) == Some(it))
        });
        spec::clause("edit::merge within", || spec::stays_within(&[&one, &other], &[&new]));
        spec::clause("edit::merge does", || Some(new == spec::join(&one, &other)));
    }
    result
}

pub fn lift(child: Child, from: u8, to: u8) -> Child {
    let old = before(&child);
    let result = lift_itself(child, from, to);
    if spec::on() {
        let new = child_data(&result);
        spec::clause("edit::lift", || {
            let it = spec::shows(Kept::Held, &old)?;
            Some(spec::shows(Kept::Held, &new) == Some(spec::lift(to.saturating_sub(from) as usize, &it)))
        });
        spec::clause("edit::lift within", || {
            (from <= to && spec::is_within(from as usize, &old)).then(|| spec::is_within(to as usize, &new))
        });
        spec::clause("edit::lift does", || Some(new == spec::raise(to.saturating_sub(from) as usize, &old)));
    }
    result
}

pub fn insert(tree: &mut Child, layer: u8, item: Item, own: u8) {
    let old = before(tree);
    let (key, value) = (item.key.clone(), item.value);
    let (at, low) = (layer as usize, own as usize);
    spec::clause("edit::insert requires own", || Some(low == spec::layer(&key) && low <= at));
    spec::clause("edit::insert requires ready", || Some(spec::is_ready_for(low, &key, at, &old)));
    insert_itself(tree, layer, item, own);
    if spec::on() {
        let new = child_data(tree);
        spec::clause("edit::insert", || spec::is_edited(|it| spec::insert(at, &key, value, it), &old, &new));
        spec::clause("edit::insert within", || spec::is_within(at, &old).then(|| spec::is_within(at, &new)));
        spec::clause("edit::insert does", || Some(new == spec::enter(low, at, &(key, value), &old)));
    }
}

pub fn replace(tree: &mut Child, key: &[u8], value: Cid) {
    let old = before(tree);
    spec::clause("edit::replace requires", || Some(spec::has_key(key, &old)));
    replace_itself(tree, key, value);
    if spec::on() {
        let new = child_data(tree);
        spec::clause("edit::replace", || spec::is_edited(|it| spec::replace(key, value, it), &old, &new));
        spec::clause("edit::replace within", || spec::stays_within(&[&old], &[&new]));
        spec::clause("edit::replace does", || Some(new == spec::renew(key, value, &old)));
    }
}

pub fn remove(tree: &mut Child, key: &[u8]) {
    let old = before(tree);
    spec::clause("edit::remove requires", || Some(spec::can_be_removed(key, &old)));
    remove_itself(tree, key);
    if spec::on() {
        let new = child_data(tree);
        spec::clause("edit::remove", || spec::is_edited(|it| spec::take_out(key, it), &old, &new));
        spec::clause("edit::remove within", || spec::stays_within(&[&old], &[&new]));
        spec::clause("edit::remove does", || Some(new == spec::strike(key, &old)));
    }
}

pub fn write(tree: Child, new_blocks: &mut Vec<(Cid, Vec<u8>)>) -> Child {
    let old = before(&tree);
    let blocks = if spec::on() { new_blocks.clone() } else { Vec::new() };
    spec::clause("edit::write requires", || Some(spec::is_within(spec::depth(&old), &old)));
    let result = write_itself(tree, new_blocks);
    if spec::on() {
        let new = child_data(&result);
        spec::clause("edit::write", || {
            let it = spec::shows(Kept::Held, &old)?;
            Some(spec::shown(&new) == spec::shut(&it) && spec::added(&blocks, new_blocks) == Some(&spec::changed(&old, &it)))
        });
        spec::clause("edit::write shown", || Some(spec::is_shown(&new) && new.is_empty() == old.is_empty()));
        spec::clause("edit::write does", || {
            let (child, added) = spec::stow(&old);
            Some(new == child && spec::added(&blocks, new_blocks) == Some(&added))
        });
    }
    result
}
