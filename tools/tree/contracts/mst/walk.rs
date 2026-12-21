use crate::node::{children_data, items_data};
use crate::read::{blames, outcome_data};

fn step_data(step: &Step) -> spec::Step {
    match step {
        Step::Node { cid, block } => spec::Step::Node((*cid, block.clone())),
        Step::Record { key, value } => spec::Step::Record(key.clone(), *value),
    }
}

fn data(walk: &Walk) -> spec::Walker {
    let frame = |frame: &Frame| spec::Frame {
        items: items_data(&frame.node.items),
        children: children_data(&frame.node.children),
        next: frame.next,
        layer: frame.layer as usize,
    };
    spec::Walker { strict: walk.strict, root: walk.root, path: walk.path.iter().map(frame).collect(), before: walk.last.clone() }
}

fn ahead_data(ahead: &Ahead) -> spec::Ahead {
    match ahead {
        Ahead::Node(cid, layer) => spec::Ahead::Node(*cid, *layer as usize),
        Ahead::Record => spec::Ahead::Record,
        Ahead::End => spec::Ahead::End,
    }
}

/// What a walk was before a call.
fn before(walk: &Walk) -> Option<spec::Walker> {
    spec::on().then(|| data(walk))
}

fn difference_data(it: &Difference) -> spec::Op {
    spec::Op { key: it.key.clone(), prev: it.old, cid: it.new }
}

/// The clause of both `new` and `strict`: all of a map's tree is still to come, if its nodes aren't too large.
fn begins(name: &'static str, root: Cid, walk: &Walk) {
    spec::clause(name, || {
        let all = spec::steps(&spec::map_at(root)?.1);
        spec::are_small(&all).then(|| spec::left(&data(walk)) == Some(all))
    });
}

impl Walk {
    fn is_well(&self, name: &'static str) {
        spec::clause(name, || Some(spec::is_walker(&data(self))));
    }

    fn ahead(&mut self) -> Ahead {
        let old = before(self);
        let result = self.ahead_itself();
        self.is_well("Walk::ahead invariant");
        spec::clause("Walk::ahead does", || Some(spec::ahead(old?) == Some((data(self), ahead_data(&result)))));
        spec::clause("Walk::ahead there", || {
            let (new, ahead) = (data(self), ahead_data(&result));
            Some(spec::is_ahead(&new, ahead) && (ahead == spec::Ahead::End || spec::has_next(&new)))
        });
        result
    }

    fn pass(&mut self) {
        let old = before(self);
        spec::clause("Walk::pass requires", || Some(spec::has_next(old.as_ref()?)));
        self.pass_itself();
        self.is_well("Walk::pass invariant");
        spec::clause("Walk::pass", || Some(spec::pass(old?) == data(self)));
    }

    fn enter<B: Blocks>(&mut self, blocks: &B, cid: Cid, layer: u8) -> Result<Vec<u8>, MstError> {
        let old = before(self);
        spec::clause("Walk::enter requires", || Some(spec::has_next(old.as_ref()?)));
        let result = self.enter_itself(blocks, cid, layer);
        self.is_well("Walk::enter invariant");
        spec::clause("Walk::enter", || {
            let outcome = outcome_data(Vec::clone, &result);
            let is_given = !matches!(outcome, spec::Outcome::NotGiven(_));
            let got = spec::with(|world| world.store.get(&cid).cloned()).filter(|_| is_given);
            Some(spec::enters(&old?, cid, layer as usize, got) == (data(self), outcome))
        });
        blames("Walk::enter fault", &result);
        result
    }

    fn record(&mut self) -> Result<(Vec<u8>, Cid), MstError> {
        let old = before(self);
        spec::clause("Walk::record requires", || Some(spec::is_ahead(old.as_ref()?, spec::Ahead::Record)));
        let result = self.record_itself();
        self.is_well("Walk::record invariant");
        spec::clause("Walk::record", || Some(spec::record_next(&old?) == Some((data(self), outcome_data(Clone::clone, &result)))));
        result
    }

    fn compare_next(&self, other: &Walk) -> Ordering {
        spec::clause("Walk::compare_next requires", || {
            Some([self, other].iter().all(|walk| spec::is_ahead(&data(walk), spec::Ahead::Record)))
        });
        let result = self.compare_next_itself(other);
        spec::clause("Walk::compare_next", || Some(spec::compare_next(&data(self), &data(other)) == Some(result)));
        result
    }

    pub fn new(root: Cid) -> Walk {
        let result = Walk::new_itself(root);
        begins("Walk::new", root, &result);
        result.is_well("Walk::new invariant");
        spec::clause("Walk::new lenient", || Some(!result.strict));
        result
    }

    pub fn strict(root: Cid) -> Walk {
        let result = Walk::strict_itself(root);
        begins("Walk::strict", root, &result);
        result.is_well("Walk::strict invariant");
        spec::clause("Walk::strict begins", || Some(spec::has_walked(root, &data(&result), &[])));
        result
    }

    pub fn next<B: Blocks>(&mut self, blocks: &B) -> Result<Option<Step>, MstError> {
        let old = if spec::on() { spec::left(&data(self)) } else { None };
        let (root, before) = (self.root, self.last.clone());
        let result = self.next_itself(blocks);
        spec::clause("Walk::next", || {
            spec::walks_on(old, &data(self), &outcome_data(|step| step.as_ref().map(step_data), &result))
        });
        self.is_well("Walk::next invariant");
        spec::clause("Walk::next step", || {
            Some(spec::steps_on(root, &before, &data(self), &outcome_data(|step| step.as_ref().map(step_data), &result)))
        });
        blames("Walk::next fault", &result);
        result
    }

    /// `next`, for the clause that speaks of all that the walk gave of the tree at `name`.
    pub fn next_after<B: Blocks>(&mut self, blocks: &B, name: Cid, given: &mut Vec<spec::Step>) -> Result<Option<Step>, MstError> {
        let had = spec::has_walked(name, &data(self), given);
        let result = self.next(blocks);
        let outcome = outcome_data(|step: &Option<Step>| step.as_ref().map(step_data), &result);
        spec::clause("Walk::next through", || spec::walks_through(name, had, given, &data(self), &outcome));
        if let spec::Outcome::Done(Some(step)) = outcome {
            given.push(step);
        }
        result
    }
}

fn all_at(items: &[Item], layer: u8, is_root: bool) -> bool {
    let result = all_at_itself(items, layer, is_root);
    spec::clause("walk::all_at", || Some(result == spec::are_at(layer as usize, is_root, &items_data(items))));
    result
}

pub fn diff<B: Blocks>(blocks: &B, old: Cid, new: Cid) -> Result<Vec<Difference>, MstError> {
    let result = diff_itself(blocks, old, new);
    spec::clause("walk::diff", || {
        spec::differ(old, new, &outcome_data(|found: &Vec<Difference>| found.iter().map(difference_data).collect(), &result))
    });
    blames("walk::diff fault", &result);
    result
}

/// The clause of both `removed` and `added`: what `record` does, and an operation made of what it gives.
fn takes(walk: &Walk, old: Option<spec::Walker>, result: &Result<Difference, MstError>, op: impl Fn((spec::Key, Cid)) -> spec::Op) -> Option<bool> {
    let (new, outcome) = spec::record_next(&old?)?;
    let outcome = match outcome {
        spec::Outcome::Done(one) => spec::Outcome::Done(op(one)),
        _ => spec::Outcome::NoTree,
    };
    Some((new, outcome) == (data(walk), outcome_data(difference_data, result)))
}

fn removed(walk: &mut Walk) -> Result<Difference, MstError> {
    let old = before(walk);
    spec::clause("walk::removed requires", || Some(spec::is_ahead(old.as_ref()?, spec::Ahead::Record)));
    let result = removed_itself(walk);
    spec::clause("walk::removed", || takes(walk, old, &result, |(key, value)| spec::Op { key, prev: Some(value), cid: None }));
    result
}

fn added(walk: &mut Walk) -> Result<Difference, MstError> {
    let old = before(walk);
    spec::clause("walk::added requires", || Some(spec::is_ahead(old.as_ref()?, spec::Ahead::Record)));
    let result = added_itself(walk);
    spec::clause("walk::added", || takes(walk, old, &result, |(key, value)| spec::Op { key, prev: None, cid: Some(value) }));
    result
}

/// `all_at`, of any items.
pub fn check_keys(items: &spec::Records, layer: u8, is_root: bool) {
    let items: Vec<Item> = items.iter().map(|(key, value)| Item { key: key.clone(), value: *value }).collect();
    all_at(&items, layer, is_root);
}
