//! What the store has, and what came of each clause.
use crate::{Block, Records, Tree, Write, load_from};
use cbor::Cid;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// The store that the clauses speak of. A thread without one checks nothing.
#[derive(Default)]
pub struct World {
    pub store: HashMap<Cid, Vec<u8>>,
    /// The whole trees that it has, as far as someone asked.
    pub loaded: HashMap<Cid, Option<Tree>>,
    /// The gets that failed, with a number for the error.
    pub failures: Vec<(Cid, u8)>,
    /// What `apply` was given: the map at the head, if there is one, and the writes.
    pub batch: Option<(Option<Records>, Vec<Write>)>,
}

thread_local! {
    static WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
    static BROKEN: Cell<usize> = const { Cell::new(0) };
}

#[derive(Default, Clone)]
pub struct Tally {
    pub held: u64,
    /// The hypotheses didn't hold.
    pub idle: u64,
    pub broken: u64,
}

static TALLIES: Mutex<BTreeMap<&'static str, Tally>> = Mutex::new(BTreeMap::new());

/// The clauses that were broken, in the order in which that happened first.
static FIRST: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

pub fn begin() {
    WORLD.with(|world| *world.borrow_mut() = Some(World::default()));
}

pub fn end() {
    WORLD.with(|world| *world.borrow_mut() = None);
}

pub fn on() -> bool {
    WORLD.with(|world| world.borrow().is_some())
}

pub fn with<T>(run: impl FnOnce(&mut World) -> T) -> T {
    WORLD.with(|world| run(world.borrow_mut().as_mut().unwrap()))
}

pub fn keep(blocks: impl IntoIterator<Item = Block>) {
    with(|world| {
        world.store.extend(blocks);
        world.loaded.clear();
    });
}

/// `Holds`, for one block.
pub fn has_block(cid: &Cid, bytes: &[u8]) -> bool {
    with(|world| world.store.get(cid).is_some_and(|held| held == bytes))
}

/// The whole tree at a CID, if the store has all of it (`IsIn`) and it isn't too large to look at.
pub fn load(cid: Cid) -> Option<Tree> {
    with(|world| {
        let World { store, loaded, .. } = world;
        load_from(store, loaded, cid, 0)
    })
}

pub fn failed(cid: Cid, error: u8) {
    with(|world| world.failures.push((cid, error)));
}

/// What `fails` says of a store.
pub fn has_failed(cid: Cid, error: u8) -> bool {
    with(|world| world.failures.contains(&(cid, error)))
}

/// A loop that never ends breaks a clause again and again.
const ENOUGH: usize = 1000;

/// Notes whether a clause holds. `None`: its hypotheses don't.
pub fn clause(name: &'static str, holds: impl FnOnce() -> Option<bool>) {
    if !on() {
        return;
    }
    let holds = holds();
    if holds == Some(false) && BROKEN.replace(BROKEN.get() + 1) == ENOUGH {
        panic!("this doesn't end");
    }
    let mut tallies = TALLIES.lock().unwrap();
    let tally = tallies.entry(name).or_default();
    match holds {
        None => tally.idle += 1,
        Some(true) => tally.held += 1,
        Some(false) => {
            tally.broken += 1;
            let mut first = FIRST.lock().unwrap();
            if !first.contains(&name) {
                first.push(name);
            }
        }
    }
}

/// All of a clause's parts, each with hypotheses of its own.
pub fn all_of<const N: usize>(parts: [Option<bool>; N]) -> Option<bool> {
    let held: Vec<bool> = parts.into_iter().flatten().collect();
    (!held.is_empty()).then(|| held.into_iter().all(|holds| holds))
}

/// How many clauses this thread saw broken.
pub fn broken() -> usize {
    BROKEN.with(|broken| broken.get())
}

pub fn tallies() -> BTreeMap<&'static str, Tally> {
    TALLIES.lock().unwrap().clone()
}

pub fn first_broken() -> Vec<&'static str> {
    FIRST.lock().unwrap().clone()
}
