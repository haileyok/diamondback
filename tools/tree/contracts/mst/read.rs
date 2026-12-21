use crate::node::{before, child_data, node_data, passed_data};
use spec::Kept;

fn number(error: BlockError) -> u8 {
    match error {
        BlockError::Missing => 0,
        BlockError::Cold => 1,
        BlockError::Failed => 2,
    }
}

pub fn outcome_data<A, B>(data_of: impl Fn(&A) -> B, result: &Result<A, MstError>) -> spec::Outcome<B> {
    match result {
        Ok(it) => spec::Outcome::Done(data_of(it)),
        Err(MstError::Key) => spec::Outcome::NoKey,
        Err(MstError::Block(_, cid)) => spec::Outcome::NotGiven(*cid),
        Err(MstError::Malformed(_) | MstError::Misplaced(_) | MstError::Unordered) => spec::Outcome::NoTree,
    }
}

pub fn ended<A>(result: &Result<A, MstError>) -> spec::Outcome<()> {
    outcome_data(|_| (), result)
}

/// The clause that each function has which reads: an error of the store's is one that it gave.
pub fn blames<A>(name: &'static str, result: &Result<A, MstError>) {
    spec::clause(name, || {
        let Err(MstError::Block(error, cid)) = result else { return None };
        Some(spec::has_failed(*cid, number(*error)))
    });
}

pub fn fetch<B: Blocks>(blocks: &B, cid: Cid) -> Result<Vec<u8>, MstError> {
    let result = fetch_itself(blocks, cid);
    spec::clause("read::fetch", || result.as_ref().ok().map(|bytes| spec::has_block(&cid, bytes)));
    blames("read::fetch fails", &result);
    spec::clause("read::fetch asked", || result.as_ref().err().map(|error| matches!(error, MstError::Block(_, its) if *its == cid)));
    result
}

pub fn parse(cid: Cid, bytes: Vec<u8>) -> Result<Node, MstError> {
    let old = if spec::on() { bytes.clone() } else { Vec::new() };
    let result = parse_itself(cid, bytes);
    spec::clause("read::parse", || {
        Some(match &result {
            Ok(it) => spec::is_parsed(cid, &old, &node_data(it)),
            Err(error) => *error == MstError::Malformed(cid) && spec::decoded(&old).is_none(),
        })
    });
    result
}

/// The bytes that the store has under a CID.
fn held(cid: Cid) -> Option<Vec<u8>> {
    spec::with(|world| world.store.get(&cid).cloned())
}

pub fn read<B: Blocks>(blocks: &B, cid: Cid) -> Result<Node, MstError> {
    let result = read_itself(blocks, cid);
    spec::clause("read::read", || {
        let it = result.as_ref().ok()?;
        Some(held(cid).is_some_and(|bytes| spec::is_parsed(cid, &bytes, &node_data(it))))
    });
    spec::clause("read::read refuses", || {
        let error = result.as_ref().err()?;
        let is_no_node = || held(cid).is_some_and(|bytes| spec::decoded(&bytes).is_none());
        Some(matches!(error, MstError::Block(_, its) if *its == cid) || *error == MstError::Malformed(cid) && is_no_node())
    });
    blames("read::read fault", &result);
    result
}

pub fn fits(node: &Node, layer: u8) -> bool {
    let result = fits_itself(node, layer);
    spec::clause("read::fits", || {
        let has_child = node.children.iter().any(|child| !child_data(child).is_empty());
        Some(result == ((!node.items.is_empty() || has_child) && (layer > 0 || !has_child)))
    });
    result
}

pub fn root_layer(bytes: &[u8]) -> u8 {
    let result = root_layer_itself(bytes);
    spec::clause("read::root_layer", || {
        let (items, kids) = spec::decoded(bytes)?;
        Some(result as usize == spec::top(&spec::node(items, kids)))
    });
    result
}

pub fn parse_root(cid: Cid, bytes: Vec<u8>, layer: u8) -> Result<Node, MstError> {
    let old = if spec::on() { bytes.clone() } else { Vec::new() };
    let result = parse_root_itself(cid, bytes, layer);
    spec::clause("read::parse_root", || {
        Some(match &result {
            Ok(it) => spec::is_parsed(cid, &old, &node_data(it)) && spec::is_within(layer as usize, &node_data(it)),
            Err(error) => {
                [MstError::Malformed(cid), MstError::Misplaced(cid)].contains(error)
                    && spec::decoded(&old).is_none_or(|(_, kids)| layer == 0 && kids.iter().any(|kid| !kid.is_empty()))
            }
        })
    });
    result
}

pub fn open<'a, B: Blocks>(blocks: &B, child: &'a mut Child, layer: u8) -> Result<Option<&'a mut Node>, MstError> {
    let old = before(child);
    spec::clause("read::open requires", || Some(spec::is_within(layer as usize, &old)));
    let result = open_itself(blocks, child, layer).map(|node| node.map(|node| node as *const Node));
    if spec::on() {
        let new = child_data(child);
        spec::clause("read::open", || spec::reads_more(layer as usize, &old, &new, &ended(&result)));
        spec::clause("read::open within", || {
            Some(match (&result, &*child) {
                (Ok(Some(it)), Child::Open(node)) => *it == &**node as *const Node && spec::is_within(layer as usize, &new),
                (Ok(Some(_)), _) => false,
                (Ok(None), _) => old.is_empty() && new.is_empty(),
                (Err(_), _) => old == new,
            })
        });
        blames("read::open fault", &result);
    }
    match (result?, child) {
        (Some(_), Child::Open(node)) => Ok(Some(node)),
        _ => Ok(None),
    }
}

fn unpass(node: Passed) -> Node {
    let old = if spec::on() { passed_data(&node) } else { spec::Child::Empty };
    spec::clause("read::unpass requires", || Some(spec::shows(Kept::Any, &old).is_some()));
    let result = unpass_itself(node);
    if spec::on() {
        let new = node_data(&result);
        spec::clause("read::unpass", || {
            let it = spec::shows(Kept::Held, &old)?;
            Some(spec::shows(Kept::Held, &new) == Some(it))
        });
        spec::clause("read::unpass changed", || {
            let it = spec::shows(Kept::Any, &old)?;
            Some(spec::changed(&new, &it) == spec::changed(&old, &it))
        });
        spec::clause("read::unpass within", || spec::stays_within(&[&old], &[&new]));
        spec::clause("read::unpass clean", || spec::is_clean(&old).then(|| spec::is_clean(&new)));
    }
    result
}

pub fn approach<B: Blocks>(blocks: &B, child: &mut Child, layer: u8, key: &[u8], own: u8) -> Result<(), MstError> {
    let old = before(child);
    spec::clause("read::approach requires", || Some(spec::is_within(layer as usize, &old)));
    let result = approach_itself(blocks, child, layer, key, own);
    if spec::on() {
        let new = child_data(child);
        spec::clause("read::approach", || spec::reads_more(layer as usize, &old, &new, &ended(&result)));
        spec::clause("read::approach near", || {
            result.as_ref().ok().map(|_| spec::is_near(own as usize, key, layer as usize, &new))
        });
        spec::clause("read::approach within", || Some(spec::is_within(layer as usize, &new)));
        blames("read::approach fault", &result);
    }
    result
}

pub fn pass(cid: Cid, bytes: Vec<u8>, key: &[u8]) -> Result<Child, MstError> {
    let old = if spec::on() { bytes.clone() } else { Vec::new() };
    let result = pass_itself(cid, bytes, key);
    spec::clause("read::pass", || {
        let is_bare = spec::blocks(&spec::bare())[0].1 == old;
        Some(match &result {
            Ok(it) => spec::is_read(cid, &old, &child_data(it)) && !is_bare,
            Err(error) => {
                [MstError::Malformed(cid), MstError::Misplaced(cid)].contains(error) && (spec::decoded(&old).is_none() || is_bare)
            }
        })
    });
    spec::clause("read::pass unchanged", || result.as_ref().ok().map(|it| spec::is_unchanged(&child_data(it))));
    // The lowest layers that the clause speaks of. What holds for them holds for all.
    spec::clause("read::pass within", || {
        let it = child_data(result.as_ref().ok()?);
        Some(spec::is_within(1, &it) && spec::is_near(0, key, 1, &it))
    });
    result
}

pub fn leads(node: &Passed, key: &[u8]) -> bool {
    let result = leads_itself(node, key);
    spec::clause("read::leads", || {
        spec::decoded(&node.bytes)?;
        Some(result == spec::leads_to(key, node.index, &node.bytes))
    });
    result
}
