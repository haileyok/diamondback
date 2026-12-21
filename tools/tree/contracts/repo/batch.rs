use spec::Applying;

fn write_data(write: &Write) -> spec::Write {
    match write {
        Write::Create { key, record } => spec::Write::Create(key.clone(), record.clone()),
        Write::Update { key, record } => spec::Write::Update(key.clone(), record.clone()),
        Write::Delete { key } => spec::Write::Delete(key.clone()),
    }
}

fn number(error: mst::BlockError) -> u8 {
    match error {
        mst::BlockError::Missing => 0,
        mst::BlockError::Cold => 1,
        mst::BlockError::Failed => 2,
    }
}

fn fault_data<A>(error: &RepoError) -> Applying<A> {
    match error {
        RepoError::BadKey(index) => Applying::BadKey(*index),
        RepoError::Exists(index) => Applying::Exists(*index),
        RepoError::Absent(index) => Applying::Absent(*index),
        RepoError::TooBig => Applying::TooBig,
        RepoError::Tree(MstError::Block(_, cid)) => Applying::NotGiven(*cid),
        RepoError::Tree(_) => Applying::NoTree,
    }
}

fn blames<A>(name: &'static str, result: &Result<A, RepoError>) {
    spec::clause(name, || {
        let Err(RepoError::Tree(MstError::Block(error, cid))) = result else { return None };
        Some(spec::has_failed(*cid, number(*error)))
    });
}

fn op_data(op: &Op) -> spec::Op {
    spec::Op { key: op.key.clone(), prev: op.prev, cid: op.cid }
}

fn ops_data(ops: &[Op]) -> Vec<spec::Op> {
    ops.iter().map(op_data).collect()
}

fn changes_data(changes: &[Change]) -> Vec<(Vec<u8>, Option<spec::Block>)> {
    changes.iter().map(|change| (change.key.clone(), change.record.clone())).collect()
}

pub fn applied_data(it: &Applied) -> spec::Applied {
    spec::Applied {
        cid: it.commit.cid,
        block: it.commit.commit_block.clone(),
        rev: it.commit.rev.to_text(),
        root: it.commit.data,
        prev: it.commit.prev,
        since: it.since.map(|rev| rev.to_text()),
        prev_root: it.prev_data,
        changes: changes_data(&it.commit.changes),
        new_nodes: it.commit.new_nodes.clone(),
        ops: ops_data(&it.ops),
        cids: it.cids.clone(),
        car: it.car.clone(),
    }
}

/// `AreOps`
pub fn are_ops(ops: &[Op]) -> bool {
    ops.iter().all(|op| {
        let action = match op.action {
            Action::Create => "create",
            Action::Update => "update",
            Action::Delete => "delete",
        };
        (op.prev.is_some() || op.cid.is_some()) && action == spec::action(op.prev, op.cid) && spec::is_key(&op.key)
    })
}

fn nets_data(nets: &[Net]) -> Vec<spec::Net> {
    nets.iter().map(|net| spec::Net { key: net.key.clone(), was: net.old, now: net.new.clone() }).collect()
}

fn noted_data(it: &Batch) -> spec::Noted {
    if !spec::on() {
        return spec::Noted { nets: vec![], keys: vec![], places: vec![] };
    }
    spec::Noted { nets: nets_data(&it.nets), keys: it.keys.clone(), places: it.places.clone() }
}

fn lent_data(blocks: &[(&Cid, &[u8])]) -> Vec<spec::Block> {
    blocks.iter().map(|(cid, bytes)| (**cid, bytes.to_vec())).collect()
}

/// The map at the head, and the writes of the batch that is on the way.
fn batch() -> Option<(spec::Records, Vec<spec::Write>)> {
    let (old, writes) = spec::with(|world| world.batch.clone())?;
    Some((old?, writes))
}

/// The writes before one, and what they left. None: they can't be done.
fn until(index: usize) -> Option<(spec::Records, Vec<spec::Write>, spec::Records)> {
    let (old, mut writes) = batch()?;
    writes.truncate(index);
    let now = spec::perform_all(&writes, &old)?;
    Some((old, writes, now))
}

pub fn apply<B: Blocks>(
    account: u32,
    did: &Did,
    head: Option<&Head>,
    blocks: &B,
    writes: Vec<Write>,
    key: &SecretKey,
    rev: Tid,
) -> Result<Applied, RepoError> {
    if !spec::on() {
        return apply_itself(account, did, head, blocks, writes, key, rev);
    }
    let old = spec::before_batch(head.map(|head| head.data));
    let all: Vec<spec::Write> = writes.iter().map(write_data).collect();
    spec::with(|world| world.batch = Some((old.clone(), all.clone())));
    let result = apply_itself(account, did, head, blocks, writes, key, rev);
    spec::with(|world| world.batch = None);

    let before = head.map(|head| spec::Head { cid: head.commit, rev: head.rev.to_text(), root: head.data });
    let outcome = match &result {
        Ok(it) => Applying::Done(applied_data(it)),
        Err(error) => fault_data(error),
    };
    spec::applies("batch::apply", (&key.public(), did.as_str()), &rev.to_text(), before.as_ref(), &all, old.as_ref(), &outcome);
    blames("batch::apply fault", &result);
    spec::clause("batch::apply ops", || {
        let it = result.as_ref().ok()?;
        old.as_ref().map(|_| are_ops(&it.ops))
    });
    spec::clause("batch::apply same", || Some(result.as_ref().ok()?.commit.account == account));
    result
}

impl Batch {
    fn is_well(&self, name: &'static str) {
        spec::clause(name, || Some(spec::is_indexed(&noted_data(self))));
    }

    fn write<B: Blocks>(&mut self, tree: &mut Tree, blocks: &B, i: usize, write: Write) -> Result<Option<Cid>, RepoError> {
        if !spec::on() {
            return self.write_itself(tree, blocks, i, write);
        }
        let (before, held) = (noted_data(self), tree.records());
        let one = write_data(&write);
        let result = self.write_itself(tree, blocks, i, write);
        spec::clause("Batch::write", || {
            let (old, mut writes, now) = until(i)?;
            if !spec::are_records(&old) || !spec::is_noted(&writes, &old, &before) || held.as_ref() != Some(&now) {
                return None;
            }
            Some(match &result {
                Ok(cid) => {
                    writes.push(one.clone());
                    let after = spec::perform(&one, &now);
                    after.is_some()
                        && tree.records() == after
                        && spec::is_noted(&writes, &old, &noted_data(self))
                        && *cid == one.written().map(|(cid, _)| cid)
                }
                Err(error) => spec::stops_at(i, &one, &now, &fault_data::<()>(error)),
            })
        });
        blames("Batch::write fault", &result);
        self.is_well("Batch::write invariant");
        result
    }

    fn note(&mut self, key: Vec<u8>, old: Option<Cid>, new: Option<(Cid, Vec<u8>)>) {
        let before = noted_data(self);
        let (name, was, after) = (key.clone(), old, new.clone());
        self.note_itself(key, old, new);
        self.is_well("Batch::note invariant");
        spec::clause("Batch::note", || {
            let (map, writes) = batch().filter(|(map, _)| spec::are_records(map))?;
            // Of the writes before this one, only `before` tells how many there are.
            let count = (0..writes.len()).find(|&count| {
                let done = &writes[..count];
                let Some(now) = spec::perform_all(done, &map) else { return false };
                let next = &writes[count];
                spec::is_noted(done, &map, &before)
                    && *next.key() == name
                    && was == spec::find(&name, &now)
                    && after == next.written()
            })?;
            Some(spec::is_noted(&writes[..count + 1], &map, &noted_data(self)))
        });
    }
}

fn search(keys: &[Vec<u8>], key: &[u8]) -> (usize, bool) {
    let result = search_itself(keys, key);
    spec::clause("batch::search", || {
        let at = spec::count_before(key, keys);
        spec::are_ascending(keys).then(|| result == (at, spec::starts_with(key, &keys[at..])))
    });
    result
}

fn slice_of<'a>(
    new_nodes: &'a [(Cid, Vec<u8>)],
    batch: &'a Batch,
    commit: &'a Cid,
    commit_block: &'a [u8],
    others: &'a [(Cid, Vec<u8>)],
) -> Vec<(&'a Cid, &'a [u8])> {
    let result = slice_of_itself(new_nodes, batch, commit, commit_block, others);
    spec::clause("batch::slice_of", || {
        let slice = lent_data(&result);
        let end = [vec![(*commit, commit_block.to_vec())], others.to_vec()].concat();
        if slice.len() < new_nodes.len() + end.len() {
            return Some(false);
        }
        let records = &slice[new_nodes.len()..slice.len() - end.len()];
        let written = spec::left_written(&noted_data(batch).nets);
        Some(
            slice == [new_nodes, records, &end].concat()
                && records.iter().all(|it| written.contains(it))
                && written.iter().all(|it| slice.contains(it))
                && spec::adds_none_twice(records, &[new_nodes, &end].concat()),
        )
    });
    result
}

fn holds(blocks: &[(&Cid, &[u8])], cid: &Cid, bytes: &[u8]) -> bool {
    let result = holds_itself(blocks, cid, bytes);
    spec::clause("batch::holds", || Some(result == lent_data(blocks).contains(&(*cid, bytes.to_vec()))));
    result
}

fn is_among(blocks: &[(Cid, Vec<u8>)], cid: &Cid, bytes: &[u8]) -> bool {
    let result = is_among_itself(blocks, cid, bytes);
    spec::clause("batch::is_among", || Some(result == blocks.contains(&(*cid, bytes.to_vec()))));
    result
}

fn size_of(blocks: &[(&Cid, &[u8])]) -> usize {
    let result = size_of_itself(blocks);
    spec::clause("batch::size_of", || Some(result == blocks.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()));
    result
}

fn car_of(root: &Cid, blocks: &[(&Cid, &[u8])]) -> Vec<u8> {
    let result = car_of_itself(root, blocks);
    spec::clause("batch::car_of", || Some(result == spec::file(*root, &lent_data(blocks))));
    result
}

fn results_of(nets: Vec<Net>) -> (Vec<Op>, Vec<Change>) {
    let given = if spec::on() { nets_data(&nets) } else { vec![] };
    let result = results_of_itself(nets);
    spec::clause("batch::results_of", || {
        let (old, writes) = batch()?;
        let new = spec::perform_all(&writes, &old)?;
        (given == spec::nets_for(&writes, &old)).then(|| {
            ops_data(&result.0) == spec::ops(&writes, &old, &new)
                && are_ops(&result.0)
                && changes_data(&result.1) == spec::changes_for(&writes, &old)
        })
    });
    result
}

/// Looks for a block among some that may have its CID or its bytes, but not both. No caller has such, unless SHA-256 breaks.
pub fn check_blocks(blocks: &[(Cid, Vec<u8>)], cid: &Cid, bytes: &[u8]) {
    is_among(blocks, cid, bytes);
    let lent: Vec<(&Cid, &[u8])> = blocks.iter().map(|(cid, bytes)| (cid, bytes.as_slice())).collect();
    holds(&lent, cid, bytes);
}
