use crate::node::{before, child_data};
use crate::read::{blames, ended, outcome_data};
use spec::Kept;

type Out = Vec<(Cid, Vec<u8>)>;

fn copy(out: &Out) -> Out {
    if spec::on() { out.clone() } else { Vec::new() }
}

impl Tree {
    fn data(&self) -> spec::Loaded {
        spec::Loaded { root: before(&self.root), layer: self.layer as usize }
    }

    /// The map that it holds, for `repo`'s clauses.
    pub fn records(&self) -> Option<spec::Records> {
        spec::records_in(&self.data())
    }

    /// The invariant of the type, after each call that may change it.
    fn is_within(&self, name: &'static str) {
        spec::clause(name, || Some(spec::is_within(self.layer as usize, &child_data(&self.root))));
    }

    pub fn empty() -> Tree {
        let result = Tree::empty_itself();
        result.is_within("Tree::empty invariant");
        spec::clause("Tree::empty", || Some(spec::is_tree_of(&result.data(), &vec![])));
        result
    }

    pub fn open(root: Cid) -> Tree {
        let result = Tree::open_itself(root);
        result.is_within("Tree::open invariant");
        spec::clause("Tree::open", || {
            let (records, _) = spec::map_at(root)?;
            Some(spec::is_tree_of(&result.data(), &records))
        });
        result
    }

    fn approach_root<B: Blocks>(&mut self, blocks: &B, key: &[u8], own: u8) -> Result<(), MstError> {
        let old = self.data();
        let result = self.approach_root_itself(blocks, key, own);
        self.is_within("Tree::approach_root invariant");
        spec::clause("Tree::approach_root", || {
            let records = spec::records_in(&old)?;
            Some(spec::is_tree_of(&self.data(), &records) && spec::is_no_fault(&spec::tree(&records), &ended(&result)))
        });
        spec::clause("Tree::approach_root there", || result.as_ref().ok().map(|_| spec::is_there(&child_data(&self.root))));
        spec::clause("Tree::approach_root idle", || spec::rests(&old, &self.data()));
        blames("Tree::approach_root fault", &result);
        result
    }

    pub fn get<B: Blocks>(&mut self, blocks: &B, key: &[u8]) -> Result<Option<Cid>, MstError> {
        let old = self.data();
        let result = self.get_itself(blocks, key);
        self.is_within("Tree::get invariant");
        spec::clause("Tree::get", || spec::gets(key, &old, &self.data(), &outcome_data(|found| *found, &result)));
        spec::clause("Tree::get idle", || spec::rests(&old, &self.data()));
        spec::clause("Tree::get has", || {
            result.as_ref().ok()?.as_ref()?;
            Some(spec::has_key(key, &child_data(&self.root)))
        });
        blames("Tree::get fault", &result);
        result
    }

    fn search<B: Blocks>(&mut self, blocks: &B, key: &[u8], own: u8) -> Result<Option<Cid>, MstError> {
        let old = self.data();
        spec::clause("Tree::search requires", || Some(own as usize == spec::layer(key)));
        let result = self.search_itself(blocks, key, own);
        self.is_within("Tree::search invariant");
        spec::clause("Tree::search", || spec::gets(key, &old, &self.data(), &outcome_data(|found| *found, &result)));
        spec::clause("Tree::search ready", || {
            let root = child_data(&self.root);
            Some(match result.as_ref().ok()? {
                None => spec::is_ready_for(own as usize, key, self.layer as usize, &root),
                Some(_) => spec::has_key(key, &root),
            })
        });
        spec::clause("Tree::search idle", || spec::rests(&old, &self.data()));
        blames("Tree::search fault", &result);
        result
    }

    pub fn put<B: Blocks>(&mut self, blocks: &B, key: &[u8], value: Cid) -> Result<Option<Cid>, MstError> {
        let old = self.data();
        let result = self.put_itself(blocks, key, value);
        self.is_within("Tree::put invariant");
        spec::clause("Tree::put", || spec::changes(key, Some(value), &old, &self.data(), &outcome_data(|found| *found, &result)));
        spec::clause("Tree::put idle", || (result == Ok(Some(value))).then(|| spec::rests(&old, &self.data()))?);
        blames("Tree::put fault", &result);
        result
    }

    fn insert(&mut self, item: Item, own: u8) {
        let old = self.data();
        let (key, value) = (item.key.clone(), item.value);
        spec::clause("Tree::insert requires own", || Some(own as usize == spec::layer(&key)));
        spec::clause("Tree::insert requires ready", || Some(spec::is_ready_for(own as usize, &key, old.layer, &old.root)));
        self.insert_itself(item, own);
        self.is_within("Tree::insert invariant");
        spec::clause("Tree::insert", || {
            let records = spec::records_in(&old)?;
            if spec::find(&key, &records).is_some() || !spec::is_key(&key) {
                return None;
            }
            Some(spec::is_tree_of(&self.data(), &spec::change(&key, Some(value), &records)))
        });
    }

    pub fn remove<B: Blocks>(&mut self, blocks: &B, key: &[u8]) -> Result<Option<Cid>, MstError> {
        let old = self.data();
        let result = self.remove_itself(blocks, key);
        self.is_within("Tree::remove invariant");
        spec::clause("Tree::remove", || spec::changes(key, None, &old, &self.data(), &outcome_data(|found| *found, &result)));
        spec::clause("Tree::remove idle", || (result == Ok(None)).then(|| spec::rests(&old, &self.data()))?);
        blames("Tree::remove fault", &result);
        result
    }

    fn trim(&mut self) {
        let old = self.data();
        self.trim_itself();
        self.is_within("Tree::trim invariant");
        spec::clause("Tree::trim", || {
            let it = spec::shows(Kept::Held, &old.root).filter(|it| spec::is_tree_in(old.layer + 1, it))?;
            let new = spec::trim(&it)?;
            Some(self.layer as usize == spec::top(&new) && spec::shows(Kept::Held, &child_data(&self.root)) == Some(new))
        });
        spec::clause("Tree::trim clean", || spec::is_clean(&old.root).then(|| spec::is_clean(&child_data(&self.root))));
    }

    pub fn finish(&mut self, new_blocks: &mut Out) -> Cid {
        let (old, blocks) = (self.data(), copy(new_blocks));
        let result = self.finish_itself(new_blocks);
        self.is_within("Tree::finish invariant");
        spec::clause("Tree::finish", || match spec::added(&blocks, new_blocks) {
            Some(added) => spec::finishes(&old, &self.data(), added, result),
            None => Some(false),
        });
        result
    }

    pub fn proof<B: Blocks>(&mut self, blocks: &B, key: &[u8], out: &mut Out) -> Result<(), MstError> {
        let (old, had) = (self.data(), copy(out));
        let result = self.proof_itself(blocks, key, out);
        self.is_within("Tree::proof invariant");
        spec::clause("Tree::proof", || match spec::added(&had, out) {
            Some(added) => spec::gives(|it| spec::way(key, it), &old, &self.data(), added, &ended(&result)),
            None => Some(false),
        });
        blames("Tree::proof fault", &result);
        result
    }

    pub fn covering<B: Blocks>(&mut self, blocks: &B, keys: &[Vec<u8>], out: &mut Out) -> Result<(), MstError> {
        let (old, had) = (self.data(), copy(out));
        let result = self.covering_itself(blocks, keys, out);
        self.is_within("Tree::covering invariant");
        spec::clause("Tree::covering", || match spec::added(&had, out) {
            Some(_) if !spec::are_sorted_keys(keys) => None,
            Some(added) => spec::gives(|it| spec::cover(keys, it), &old, &self.data(), added, &ended(&result)),
            None => Some(false),
        });
        blames("Tree::covering fault", &result);
        result
    }
}

fn bare() -> Child {
    let result = bare_itself();
    spec::clause("tree::bare", || Some(spec::shows(Kept::Held, &child_data(&result)) == Some(spec::bare())));
    spec::clause("tree::bare within", || Some(spec::is_within(0, &child_data(&result))));
    spec::clause("tree::bare does", || {
        let bare = spec::Child::Open { items: vec![], children: vec![spec::Child::Empty], read: None };
        Some(child_data(&result) == bare)
    });
    result
}

fn search<B: Blocks>(blocks: &B, child: &mut Child, layer: u8, key: &[u8], own: u8) -> Result<Option<Cid>, MstError> {
    let (old, at) = (before(child), layer as usize);
    spec::clause("tree::search requires", || Some(spec::is_within(at, &old)));
    let result = search_itself(blocks, child, layer, key, own);
    if spec::on() {
        let new = child_data(child);
        spec::clause("tree::search", || spec::reads_more(at, &old, &new, &ended(&result)));
        spec::clause("tree::search found", || {
            let found = result.as_ref().ok()?;
            Some(spec::get(key, &spec::shows(Kept::Any, &new)?) == Some(*found))
        });
        spec::clause("tree::search ready", || {
            Some(match result.as_ref().ok()? {
                None => spec::is_ready_for(own as usize, key, at, &new),
                Some(_) => spec::has_key(key, &new),
            })
        });
        spec::clause("tree::search within", || Some(spec::is_within(at, &new)));
        blames("tree::search fault", &result);
    }
    result
}

fn open_beside<B: Blocks>(blocks: &B, child: &mut Child, layer: u8, key: &[u8]) -> Result<(), MstError> {
    let (old, at) = (before(child), layer as usize);
    spec::clause("tree::open_beside requires", || Some(spec::is_within(at, &old)));
    let result = open_beside_itself(blocks, child, layer, key);
    if spec::on() {
        let new = child_data(child);
        spec::clause("tree::open_beside", || spec::reads_more(at, &old, &new, &ended(&result)));
        spec::clause("tree::open_beside ready", || {
            (result.is_ok() && spec::has_key(key, &old)).then(|| spec::can_be_removed(key, &new))
        });
        spec::clause("tree::open_beside within", || Some(spec::is_within(at, &new)));
        blames("tree::open_beside fault", &result);
    }
    result
}

fn open_seam<B: Blocks>(blocks: &B, before: &mut Child, after: &mut Child, layer: u8) -> Result<(), MstError> {
    let (one, other, at) = (crate::node::before(before), crate::node::before(after), layer as usize);
    spec::clause("tree::open_seam requires", || Some(spec::is_within(at, &one) && spec::is_within(at, &other)));
    let result = open_seam_itself(blocks, before, after, layer);
    if spec::on() {
        let (first, second) = (child_data(before), child_data(after));
        spec::clause("tree::open_seam", || {
            let more = |old, new| spec::reads_more(at, old, new, &spec::Outcome::Done(()));
            let faults = || {
                let (it, its) = (spec::stands(&one)?, spec::stands(&other)?);
                let is_no_fault = |tree| spec::is_no_fault(tree, &ended(&result));
                (spec::is_whole(at, &it) && spec::is_whole(at, &its)).then(|| is_no_fault(&it) || is_no_fault(&its))
            };
            spec::all_of([more(&one, &first), more(&other, &second), faults()])
        });
        spec::clause("tree::open_seam still", || {
            Some(first.is_empty() == one.is_empty() && second.is_empty() == other.is_empty())
        });
        spec::clause("tree::open_seam ready", || result.as_ref().ok().map(|_| spec::is_seam_open(&first, &second)));
        spec::clause("tree::open_seam within", || Some(spec::is_within(at, &first) && spec::is_within(at, &second)));
        blames("tree::open_seam fault", &result);
    }
    result
}

fn open_top<B: Blocks>(blocks: &B, child: &mut Child, layer: u8) -> Result<(), MstError> {
    let (old, at) = (before(child), layer as usize);
    spec::clause("tree::open_top requires", || Some(spec::is_within(at, &old)));
    let result = open_top_itself(blocks, child, layer);
    if spec::on() {
        let new = child_data(child);
        spec::clause("tree::open_top", || spec::reads_more(at, &old, &new, &ended(&result)));
        spec::clause("tree::open_top ready", || result.as_ref().ok().map(|_| spec::is_open_at_top(&new)));
        spec::clause("tree::open_top within", || Some(spec::is_within(at, &new)));
        blames("tree::open_top fault", &result);
    }
    result
}

fn give(child: &Child, out: &mut Out) {
    let had = copy(out);
    give_itself(child, out);
    spec::clause("tree::give", || Some(spec::added(&had, out) == Some(&spec::own_block(&child_data(child)))));
}

fn give_path<B: Blocks>(blocks: &B, child: &mut Child, layer: u8, key: &[u8], own: u8, out: &mut Out) -> Result<(), MstError> {
    let (old, had, at) = (before(child), copy(out), layer as usize);
    spec::clause("tree::give_path requires", || Some(spec::is_within(at, &old)));
    let result = give_path_itself(blocks, child, layer, key, own, out);
    if spec::on() {
        let new = child_data(child);
        spec::clause("tree::give_path", || match spec::added(&had, out) {
            Some(added) => spec::gives_of(|it| spec::way(key, it), &old, &new, added, &ended(&result)),
            None => Some(false),
        });
        spec::clause("tree::give_path read", || spec::reads_more(at, &old, &new, &ended(&result)));
        spec::clause("tree::give_path within", || Some(spec::is_within(at, &new)));
        blames("tree::give_path fault", &result);
    }
    result
}

fn give_spans<B: Blocks>(blocks: &B, child: &mut Child, layer: u8, keys: &[Vec<u8>], out: &mut Out) -> Result<(), MstError> {
    let (old, had, at) = (before(child), copy(out), layer as usize);
    spec::clause("tree::give_spans requires", || Some(spec::is_within(at, &old)));
    let result = give_spans_itself(blocks, child, layer, keys, out);
    if spec::on() {
        let new = child_data(child);
        // Any span that has all of the keys gives the same. These are the widest and the narrowest.
        spec::clause("tree::give_spans", || {
            let Some(added) = spec::added(&had, out) else { return Some(false) };
            if !spec::are_sorted_keys(keys) {
                return None;
            }
            let spans = [(None, None), (keys.first().map(|key| key.as_slice()), keys.last().map(|key| key.as_slice()))];
            let mut holds = true;
            for (low, high) in spans {
                holds &= spec::gives_of(|it| spec::cover_here(low, high, keys, it), &old, &new, added, &ended(&result))?;
            }
            Some(holds)
        });
        spec::clause("tree::give_spans read", || spec::reads_more(at, &old, &new, &ended(&result)));
        spec::clause("tree::give_spans within", || Some(spec::is_within(at, &new)));
        blames("tree::give_spans fault", &result);
    }
    result
}

fn passes_to_all(child: &Child, keys: &[Vec<u8>]) -> bool {
    spec::clause("tree::passes_to_all requires", || Some(spec::shows(Kept::Any, &child_data(child)).is_some()));
    let result = passes_to_all_itself(child, keys);
    spec::clause("tree::passes_to_all", || {
        (result && spec::are_sorted_keys(keys)).then(|| !keys.is_empty() && spec::leads_to_all(keys, &child_data(child)))
    });
    result
}

fn position(keys: &[Vec<u8>], start: usize, key: &[u8]) -> (usize, bool) {
    spec::clause("tree::position requires", || Some(start <= keys.len()));
    let result = position_itself(keys, start, key);
    spec::clause("tree::position", || {
        let at = start + spec::count_before(key, &keys[start..]);
        Some(result == (at, spec::starts_with(key, &keys[at..])))
    });
    spec::clause("tree::position fits", || Some(start <= result.0 && result.0 + usize::from(result.1) <= keys.len()));
    result
}

/// Calls each function that has something in memory to work on with `one`, wherever its `requires` lets it. No caller may ever
/// make such a state, but the contract speaks of it.
pub fn call_all<B: Blocks>(blocks: &B, one: &spec::Child, other: &spec::Child, layer: u8, key: &[u8], value: Cid, keys: &[Vec<u8>]) {
    let (at, own) = (layer as usize, spec::layer(key));
    let child = || crate::node::child_of(one);
    let item = || Item { key: key.to_vec(), value };
    let mut out = vec![(value, vec![])];
    if spec::is_open_to(key, one) {
        edit::split(child(), key);
    }
    if spec::is_seam_open(one, other) {
        edit::merge(child(), crate::node::child_of(other));
    }
    edit::lift(child(), layer, layer + 2);
    if own <= at && spec::is_ready_for(own, key, at, one) {
        edit::insert(&mut child(), layer, item(), own as u8);
    }
    if spec::has_key(key, one) {
        edit::replace(&mut child(), key, value);
    }
    if spec::can_be_removed(key, one) {
        edit::remove(&mut child(), key);
    }
    if spec::is_within(spec::depth(one), one) {
        edit::write(child(), &mut out);
    }
    give(&child(), &mut out);
    if spec::shows(Kept::Any, one).is_some() {
        passes_to_all(&child(), keys);
    }
    if !spec::is_within(at, one) {
        return;
    }
    let _ = open(blocks, &mut child(), layer);
    let _ = approach(blocks, &mut child(), layer, key, own as u8);
    let _ = search(blocks, &mut child(), layer, key, own as u8);
    let _ = open_beside(blocks, &mut child(), layer, key);
    let _ = open_top(blocks, &mut child(), layer);
    let _ = give_path(blocks, &mut child(), layer, key, own as u8, &mut out);
    let _ = give_spans(blocks, &mut child(), layer, keys, &mut out);
    if spec::is_within(at, other) {
        let _ = open_seam(blocks, &mut child(), &mut crate::node::child_of(other), layer);
    }
    let tree = || Tree { root: child(), layer };
    tree().trim();
    if spec::is_ready_for(own, key, at, one) {
        tree().insert(item(), own as u8);
    }
    let _ = tree().put(blocks, key, value);
    let _ = tree().remove(blocks, key);
    let _ = tree().covering(blocks, keys, &mut out);
    tree().finish(&mut out);
}
