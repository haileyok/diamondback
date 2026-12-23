//! A copy of the store elsewhere while it runs, as crates/backup makes one (`store::ship`), and a store that is made of it again (`store::jump`). What that crate does with threads and a
//! bucket is one step after the other here: the log goes out piece by piece, and before each what it names. The copies come late, fail for a while, or not at all.
//!
//! Whatever is said to be there has to open as the store was at that point: not older, not newer, and the same store as after a crash there. Then the log goes on further ahead, and the life of
//! the store with it, also with a second copy.

use super::*;
use std::collections::VecDeque;
use store::batch::{Part, decode};
use store::disk::{Disk, DiskFile, OpenError};
use store::jump::{jump_on, landing, settle_on};
use store::ship::{Copier, Piece, Shipped, Shipping};

/// What was sent of a checkpoint. It is good for each point from `end` on, with the log from `oldest` on.
#[derive(Clone)]
struct Index {
    from: u64,
    end: u64,
    oldest: u64,
    bytes: Arc<Vec<u8>>,
}

/// A piece of the log, and how many batches there are up to its end, at least and at most.
struct Sent {
    piece: Piece,
    surely: usize,
    most: usize,
}

/// What is elsewhere, and who brings it there.
struct Copy {
    random: Random,
    shipping: Option<Shipping<Sim>>,
    /// The accounts' files, by their paths.
    files: BTreeMap<String, Arc<Vec<u8>>>,
    /// Of these, what this process has sent since the store gave it. The housekeeper may write another file with the name of one that he has thrown away, or that a crash has undone.
    sent: BTreeSet<String>,
    /// Those that a cleaning would leave: what the last list has, and what came since it began.
    listed: BTreeSet<String>,
    pieces: Vec<Arc<Sent>>,
    indexes: Vec<Index>,
    /// Where the log goes on, and up to where its batches are known to be told.
    at: u64,
    told: usize,
    /// Points from here on are good. None: there is no list yet.
    good_from: Option<u64>,
    /// A list that was made, and up to where the log has to be elsewhere before it counts.
    fresh: Option<(BTreeSet<String>, u64)>,
    /// Accounts of which a file was gone before it could be copied, and since when. Then from where to where that was.
    lacking: BTreeMap<u32, u64>,
    broken: Vec<(u64, u64)>,
    /// What the housekeeper has given, and nobody has copied yet.
    orders: VecDeque<String>,
    /// What is wrong with what the store has said.
    wrong: Option<String>,
    counts: Seen,
}

#[derive(Default, Debug, Clone, Copy)]
struct Seen {
    pieces: usize,
    files: usize,
    late: usize,
    gone: usize,
    gaps: usize,
    jumps: usize,
    lists: usize,
    indexes: usize,
    asked: usize,
    deleted: usize,
    /// Stores that were made of a copy, of these without a checkpoint, and not at the newest point.
    made: usize,
    bare: usize,
    older: usize,
    lives: usize,
    /// Jumps that were cut off, and those of them that had come to their end.
    cut: usize,
    whole: usize,
}

struct Elsewhere(Mutex<Copy>);

impl Copier for Elsewhere {
    fn may_begin(&self) -> bool {
        true
    }

    fn begin(&self, paths: &[String]) {
        let mut copy = self.0.lock().unwrap();
        for path in paths {
            copy.is_another(path);
            copy.sent.remove(path);
            copy.orders.push_back(path.clone());
        }
        if copy.random.one_in(2) {
            copy.work(usize::MAX);
        }
    }

    fn is_there(&self, paths: &[String]) -> bool {
        let mut copy = self.0.lock().unwrap();
        copy.counts.asked += 1;
        match copy.random.below(6) {
            // The other side is away, so nobody waits for it.
            0 => return true,
            1 => {}
            2..=3 => copy.work(1),
            _ => copy.work(usize::MAX),
        }
        paths.iter().all(|path| copy.sent.contains(path))
    }

    fn deleted(&self, _: store::Position) {
        self.0.lock().unwrap().counts.deleted += 1;
    }
}

fn read_all(file: &impl DiskFile) -> Vec<u8> {
    let mut bytes = vec![0; file.length().unwrap() as usize];
    assert!(file.read(0, &mut bytes, Reads::Wait).is_ok());
    bytes
}

impl Copy {
    fn new(seed: u64) -> Copy {
        Copy {
            random: Random::new(seed),
            shipping: None,
            files: BTreeMap::new(),
            sent: BTreeSet::new(),
            listed: BTreeSet::new(),
            pieces: Vec::new(),
            indexes: Vec::new(),
            at: 0,
            told: 0,
            good_from: None,
            fresh: None,
            lacking: BTreeMap::new(),
            broken: Vec::new(),
            orders: VecDeque::new(),
            wrong: None,
            counts: Seen::default(),
        }
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        Some(read_all(&self.shipping.as_ref()?.open(path).ok()??))
    }

    /// The store never gives a name to a second file, so what is elsewhere under this one is this one.
    fn is_another(&mut self, path: &str) {
        if let (Some(before), Some(now)) = (self.files.get(path), self.read(path))
            && **before != now
        {
            self.wrong.get_or_insert(format!("{path} was given before with other bytes: {} and now {}", before.len(), now.len()));
        }
    }

    /// For what the log names. `false`: it is gone.
    fn bring(&mut self, path: &str) -> bool {
        if !self.sent.contains(path) {
            let Some(bytes) = self.read(path) else { return false };
            self.files.insert(path.to_string(), Arc::new(bytes));
            self.sent.insert(path.to_string());
            self.counts.files += 1;
        }
        self.name_in_lists(path);
        true
    }

    fn name_in_lists(&mut self, path: &str) {
        self.listed.insert(path.to_string());
        if let Some((listed, _)) = &mut self.fresh {
            listed.insert(path.to_string());
        }
    }

    /// So many of the housekeeper's files.
    fn work(&mut self, most: usize) {
        for _ in 0..most {
            let Some(path) = self.orders.pop_front() else { return };
            self.bring(&path);
        }
    }

    /// The log, as far as it is durable. `told`: so many batches are.
    fn send(&mut self, told: usize, submitted: usize) -> Result<(), String> {
        let shipping = self.shipping.clone().unwrap();
        let first = self.pieces.len();
        loop {
            let most = *self.random.pick(&[1, 4096, 20_000, 1 << 20]);
            match shipping.read_log(self.at, most).map_err(|error| format!("the log at {:x}: {error}", self.at))? {
                Shipped::Nothing => break,
                Shipped::Jump(to) => {
                    if to <= self.at {
                        return Err(format!("a jump from {:x} to {to:x}", self.at));
                    }
                    self.counts.jumps += 1;
                    self.at = to;
                }
                Shipped::Gone(to) => {
                    if to <= self.at {
                        return Err(format!("{:x} is gone, and the log begins at {to:x}", self.at));
                    }
                    self.counts.gaps += 1;
                    self.pieces.clear();
                    self.indexes.clear();
                    self.lacking.clear();
                    self.broken.clear();
                    (self.at, self.good_from, self.fresh) = (to, None, None);
                }
                Shipped::Piece(piece) => {
                    let sizes: u64 = piece.groups.iter().map(|length| (*length as usize).next_multiple_of(store::group::PAGE) as u64).sum();
                    if piece.start != self.at || piece.end != piece.start + sizes || piece.end > piece.durable || piece.bytes.len() != piece.groups.iter().map(|it| *it as usize).sum::<usize>() {
                        return Err(format!("a piece from {:x} to {:x} at {:x}, durable up to {:x}", piece.start, piece.end, self.at, piece.durable));
                    }
                    self.take(piece, submitted)?;
                }
            }
        }
        let first = first.min(self.pieces.len());
        // Whoever was told so before finds it at the end of the last one.
        if let Some(last) = self.pieces[first..].last_mut() {
            Arc::get_mut(last).unwrap().surely = told;
        }
        if shipping.durable() > self.at {
            return Err(format!("the log is durable up to {:x}, and nothing came behind {:x}", shipping.durable(), self.at));
        }
        self.told = told;
        // A crash may undo what the last views had. So a list counts once all of that is durable, and here.
        if let Some((listed, end)) = self.fresh.take_if(|fresh| fresh.1 <= self.at) {
            // What isn't in it and came before it is gone from here on.
            (self.listed, self.good_from) = (listed, Some(end));
            self.counts.lists += 1;
        }
        Ok(())
    }

    fn take(&mut self, piece: Piece, submitted: usize) -> Result<(), String> {
        let mut named: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        for (from, to) in &piece.batches {
            for part in decode(&piece.bytes[*from..*to]).ok_or("a batch that can't be read")? {
                match part {
                    Part::Files(files) => {
                        let mut paths = vec![names::top(files.account, files.top)];
                        if files.base != 0 {
                            paths.push(names::base(files.account, files.base));
                        }
                        named.insert(files.account, paths);
                    }
                    Part::Deletion { account } => {
                        named.remove(&account);
                        self.is_whole(account, piece.end);
                    }
                    _ => {}
                }
            }
        }
        for (account, paths) in named {
            self.is_whole(account, piece.end);
            for path in paths {
                self.counts.late += !self.files.contains_key(&path) as usize;
                if !self.bring(&path) {
                    self.counts.gone += 1;
                    self.lacking.entry(account).or_insert(piece.start);
                }
            }
        }
        self.at = piece.end;
        self.counts.pieces += 1;
        self.pieces.push(Arc::new(Sent { piece, surely: self.told, most: submitted }));
        Ok(())
    }

    /// From this point on nothing of the account's is lacking.
    fn is_whole(&mut self, account: u32, end: u64) {
        if let Some(since) = self.lacking.remove(&account) {
            self.broken.push((since, end));
        }
    }

    fn is_broken(&self, at: u64) -> bool {
        self.lacking.values().any(|since| at > *since) || self.broken.iter().any(|(since, end)| at > *since && at < *end)
    }

    /// All that the state needs, one account after the other. `end`: up to where there are batches, durable or not. A view may have a name of the last ones, and the list has it in the place
    /// of the one before. So a point is good only behind these.
    fn list(&mut self, end: u64) {
        let shipping = self.shipping.clone().unwrap();
        self.fresh = Some((BTreeSet::new(), end));
        let (mut accounts, mut left) = (Vec::new(), VecDeque::from([0]));
        while let Some(account) = left.pop_front() {
            accounts.push(account);
            if left.is_empty() {
                left.extend(shipping.accounts_after(account, 2));
            }
        }
        for account in accounts {
            if let Some(view) = shipping.view(account) {
                for path in view.file_names() {
                    // One that is there isn't looked at again. The view keeps the others.
                    if self.files.contains_key(&path) {
                        self.name_in_lists(&path);
                    } else if !self.bring(&path) {
                        self.wrong.get_or_insert(format!("{path} is gone, and there is a view of it"));
                    }
                }
            }
        }
    }

    fn look_for_checkpoints(&mut self) {
        let shipping = self.shipping.clone().unwrap();
        let Some(from) = shipping.checkpoints().ok().and_then(|all| all.first().copied()) else { return };
        if self.indexes.iter().any(|index| index.from == from) {
            return;
        }
        let oldest = shipping.segments()[0];
        let end = shipping.durable();
        if let Some(bytes) = self.read(&names::checkpoint(from)) {
            self.indexes.push(Index { from, end, oldest, bytes: Arc::new(bytes) });
            self.counts.indexes += 1;
        }
    }

    /// Makes a disk with the state at the end of this piece. None: nobody has said that this can be done.
    fn make(&mut self, at: usize) -> Option<Sim> {
        let point = self.pieces[at].piece.end;
        if self.good_from.is_none_or(|good| point < good) || self.is_broken(point) {
            return None;
        }
        let first = self.pieces[0].piece.start;
        let ways: Vec<Option<Index>> = self.indexes.iter().filter(|index| index.end <= point && index.oldest >= first).cloned().map(Some).collect();
        let origin = self.shipping.as_ref().unwrap().origin();
        // No replay goes over a jump. Without a checkpoint it takes the whole log.
        let is_whole = first == origin && self.pieces[..=at].windows(2).all(|two| two[0].piece.end == two[1].piece.start);
        let ways = if is_whole { [ways, vec![None]].concat() } else { ways };
        if ways.is_empty() {
            return None;
        }
        let index = self.random.pick(&ways).clone();
        self.counts.bare += index.is_none() as usize;
        let from = index.as_ref().map_or(first, |index| index.oldest);
        let disk = Sim::new(self.random.next());
        disk.make().unwrap();
        for folder in ["log", "index"] {
            disk.make_folder(folder).unwrap();
        }
        for number in 0..names::FOLDERS {
            disk.make_folder(&names::folder_at(number)).unwrap();
        }
        let mut segments: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
        for Sent { piece, .. } in self.pieces[..=at].iter().map(|sent| &**sent).filter(|sent| sent.piece.end > from) {
            let file = segments.entry(piece.first).or_insert_with(|| vec![0; piece.length as usize]);
            file[..piece.front.len()].copy_from_slice(&piece.front);
            let (mut at, mut from) = (piece.start, 0);
            for length in &piece.groups {
                let length = *length as usize;
                let place = HEADER + (at - piece.first) as usize;
                file[place..place + length].copy_from_slice(&piece.bytes[from..from + length]);
                from += length;
                at += length.next_multiple_of(HEADER) as u64;
            }
        }
        for (first, bytes) in segments {
            put(&disk, &names::segment(first), &bytes);
        }
        if let Some(index) = index {
            put(&disk, &names::checkpoint(index.from), &index.bytes);
        }
        Some(disk)
    }
}

fn put(disk: &Sim, path: &str, bytes: &[u8]) {
    let file = disk.create(path).unwrap();
    file.write(0, bytes).unwrap();
    file.sync().unwrap();
    disk.sync_folder(path.rsplit_once('/').unwrap().0).unwrap();
}

/// A run with a copy elsewhere.
struct Two {
    run: Run,
    elsewhere: Arc<Elsewhere>,
}

impl Two {
    fn new(house: House, seed: u64) -> Two {
        let mut run = Run::closed(house, seed);
        let elsewhere = Arc::new(Elsewhere(Mutex::new(Copy::new(seed ^ 0xc0b1))));
        run.options.copier = Some(elsewhere.clone());
        run.open();
        let mut two = Two { run, elsewhere };
        two.begin(true);
        two
    }

    fn copy(&self) -> std::sync::MutexGuard<'_, Copy> {
        self.elsewhere.0.lock().unwrap()
    }

    /// A process begins. What the last one had in memory is gone.
    fn begin(&mut self, is_new: bool) {
        let shipping = self.run.engine().shipping();
        let batches = self.run.world.state().batches;
        let mut copy = self.copy();
        copy.orders.clear();
        copy.sent.clear();
        copy.fresh = None;
        if is_new {
            copy.at = shipping.segments()[0];
        }
        let is_older = shipping.durable() < copy.at;
        copy.shipping = Some(shipping);
        copy.told = copy.told.min(batches);
        let durable = copy.pieces.iter().map(|sent| sent.surely).max().unwrap_or(0);
        for sent in &mut copy.pieces {
            if let Some(sent) = Arc::get_mut(sent) {
                sent.most = sent.most.min(batches);
            }
        }
        drop(copy);
        // Then the server would refuse to start.
        self.must(if is_older { Err("the store is older than its copy".into()) } else { Ok(()) });
        self.must(if durable > batches { Err(format!("the copy has {durable} batches, and the store {batches}")) } else { Ok(()) });
    }

    fn must(&self, result: Same) {
        let wrong = self.copy().wrong.take();
        self.run.must(result.and(wrong.map_or(Ok(()), Err)), "a copy");
    }

    /// Something of what the backup's threads do.
    fn step(&mut self) {
        let (told, submitted) = (self.run.durable(), self.run.world.state().batches);
        let end = self.run.engine().figures().end;
        let mut copy = self.copy();
        let result = match copy.random.below(12) {
            0..=5 => copy.send(told, submitted),
            6..=7 => Ok(copy.work(2)),
            8..=9 => Ok(copy.look_for_checkpoints()),
            _ if copy.fresh.is_none() && copy.good_from.is_none() || copy.random.one_in(8) => Ok(copy.list(end)),
            _ => Ok(()),
        };
        drop(copy);
        self.must(result);
    }

    fn live(&mut self, steps: usize, often: usize) {
        for _ in 0..steps {
            if self.run.sim.is_dead() {
                return;
            }
            if self.run.random.one_in(60) {
                // The disk doesn't take something for a while. Then files are written once more, and the log may have to wait for its next one.
                let (what, path) = *self.run.random.pick(&[(What::Create, "log/next"), (What::Create, "accounts"), (What::Write, "accounts"), (What::Sync, "accounts"), (What::SyncFolder, "accounts")]);
                self.run.sim.fail(what, path, self.run.random.below(3), 1 + self.run.random.below(4));
                self.run.is_short = true;
            }
            self.run.step();
            if !self.run.sim.is_dead() && self.run.random.one_in(often) {
                self.step();
            }
        }
    }

    /// Makes a store of the copy, and compares. Gives it with its number of batches, and where it ends.
    fn make(&mut self, is_newest: bool) -> Option<(Sim, usize, u64)> {
        let mut copy = self.copy();
        if copy.pieces.is_empty() {
            return None;
        }
        let last = copy.pieces.len() - 1;
        let at = if is_newest { last } else { copy.random.below(last + 1) };
        let sent = copy.pieces[at].clone();
        let disk = copy.make(at)?;
        copy.counts.made += 1;
        copy.counts.older += (at < last) as usize;
        let files = copy.files.clone();
        let listed = copy.listed.clone();
        drop(copy);

        let point = sent.piece.end;
        let options = Options { copier: None, ..self.run.options.clone() };
        let engine = match Engine::open_on(disk.clone(), &options) {
            Ok(engine) => engine,
            Err(error) => {
                let copy = self.copy();
                let pieces = copy.pieces.iter().map(|sent| format!("{:x}..{:x} of {:x}", sent.piece.start, sent.piece.end, sent.piece.first)).collect::<Vec<_>>();
                let indexes = copy.indexes.iter().map(|index| format!("{:x}, good from {:x} on, with {:x}", index.from, index.end, index.oldest)).collect::<Vec<_>>();
                let has = disk.files();
                drop(copy);
                self.must(Err(format!("it doesn't open at {point:x}: {error}. It has {has:?}. Pieces: {pieces:?}. Checkpoints: {indexes:?}")));
                return None;
            }
        };
        let shipping = engine.shipping();
        self.must(if shipping.durable() == point { Ok(()) } else { Err(format!("it ends at {:x}, and not at {point:x}", shipping.durable())) });
        let mut accounts = vec![0];
        while let more = shipping.accounts_after(*accounts.last().unwrap(), 3)
            && !more.is_empty()
        {
            accounts.extend(more);
        }
        let views: Vec<_> = accounts.iter().filter_map(|account| shipping.view(*account)).collect();
        for path in views.iter().flat_map(|view| view.file_names()) {
            match files.get(&path).filter(|_| listed.contains(&path)) {
                Some(bytes) => put(&disk, &path, bytes),
                None => self.must(Err(format!("the state at {point:x} names {path}, and that isn't there"))),
            }
        }
        for view in &views {
            let (_, faults) = view.check();
            // A repository that came as a whole can have digests that aren't those of its records, and nobody has looked.
            self.must(if faults.is_empty() || self.run.world.taste.crafted { Ok(()) } else { Err(faults.join(", ")) });
        }
        drop(views);
        let batches = self.compare(&engine, sent.surely, sent.most, point);
        assert!(engine.close().is_ok());
        Some((disk, batches, point))
    }

    fn compare(&self, engine: &Engine<Sim>, surely: usize, most: usize, point: u64) -> usize {
        let mut random = Random::new(self.run.seed ^ point);
        let most = most.min(self.run.world.state().batches);
        match which(engine, &self.run.world, surely, most, self.run.kept_since(), false, &mut random) {
            Ok((batches, _)) => batches,
            Err(difference) => {
                self.must(Err(format!("made of the copy at {point:x}: {difference}")));
                unreachable!()
            }
        }
    }

    /// The disk is lost, and the store goes on as it was in the copy, further ahead. `is_empty`: with a new copy that has nothing of the one before.
    fn go_on(&mut self, is_newest: bool, is_empty: bool) -> bool {
        let Some((disk, batches, point)) = self.make(is_newest) else { return false };
        let end = self.run.engine().shipping().durable();
        // Beyond the last file, or nobody could see that there is a jump. A real one is by 2^40 at least.
        let to = end + (1 << 20) + self.run.random.below(1 << 30) as u64;
        let options = Options { copier: None, ..self.run.options.clone() };
        // Whenever it is cut off, it can be done again, also if that is cut off too.
        let (mut disk, mut jumped) = (disk, None);
        while jumped.is_none() {
            if self.run.random.one_in(2) {
                let within = *self.run.random.pick(&[4, 12, 40]);
                disk.crash_at(Some(1 + self.run.random.below(within) as u64));
            }
            let done = jump_on(&disk, &options, to);
            disk.unlock();
            if !disk.is_dead() {
                disk.crash_at(None);
                jumped = Some(done);
                break;
            }
            self.copy().counts.cut += 1;
            disk = if self.run.random.one_in(2) { disk.crash(self.run.random.next()) } else { disk.kill() };
            disk.lock().unwrap();
            let is_done = settle_on(&disk, landing(to).unwrap());
            disk.unlock();
            match is_done {
                Ok(true) => {
                    self.copy().counts.whole += 1;
                    jumped = Some(Ok((point, landing(to).unwrap())));
                }
                Ok(false) => {}
                Err(error) => jumped = Some(Err(error)),
            }
        }
        let jumped = jumped.unwrap();
        let (from, to) = match jumped {
            Ok(it) => it,
            Err(error) => {
                self.must(Err(format!("no jump from {point:x} to {to:x}: {error}")));
                return false;
            }
        };
        assert!(from == point && to > end);
        let disk = if self.run.random.one_in(2) { disk.crash(self.run.random.next()) } else { disk.kill() };
        (self.run.coming, self.run.engine) = (None, None);
        self.run.seen.clear();
        self.run.world.go_back(batches);
        self.run.told = Arc::default();
        self.run.told.durable.store(batches, Ordering::Relaxed);
        self.run.sim = disk;
        self.run.open();
        self.run.settle(batches);
        assert_eq!(self.run.world.state().batches, batches);
        let mut copy = self.copy();
        copy.counts.lives += 1;
        copy.good_from = None;
        copy.told = batches;
        // The old store may have written more there, which nobody goes on from.
        copy.pieces.retain(|sent| sent.piece.end <= point);
        copy.lacking.clear();
        copy.broken.clear();
        copy.indexes.clear();
        copy.at = to;
        if is_empty {
            copy.pieces.clear();
            copy.files.clear();
        }
        drop(copy);
        self.begin(is_empty);
        true
    }
}

/// `renumber` jumps in a folder that somebody has only once. The power goes at each operation of that, and now and then once more while that is taken back. What is left then has to be as it was, or the jump has to be whole,
/// and in both cases it can go on.
#[test]
fn a_jump_that_is_cut_off() {
    let mut tally = Tally::new();
    for (house, seed) in lives(12_500_000, 6) {
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        for _ in 0..60 {
            run.step();
        }
        let (disk, end) = run.stop();
        let batches = run.world.state().batches;
        let to = end + (1 << 40);
        for at in 1.. {
            let cut = disk.snapshot();
            cut.crash_at(Some(at));
            let done = jump_on(&cut, &run.options, to).is_ok();
            let kind = cut.trace().lines().last().unwrap_or_default().trim().trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string();
            let left = if cut.is_dead() || run.random.one_in(2) { cut.crash(at) } else { cut.kill() };
            for again in [false, true] {
                let mut left = left.snapshot();
                let case = format!("{house:?}, STORE_SEED={seed}, cut off at operation {at} ({kind}), {}", if again { "and begun again" } else { "and opened" });
                if run.random.one_in(3) {
                    left.crash_at(Some(1 + run.random.below(3) as u64));
                    let _ = settle_on(&left, landing(to).unwrap());
                    left = left.crash(at);
                }
                left.lock().unwrap();
                let is_whole = settle_on(&left, landing(to).unwrap()).unwrap();
                left.unlock();
                assert!(is_whole || !done, "{case}: it says that the jump isn't there");
                count(&mut tally, if is_whole { "the jump was whole: fine" } else { "taken back: fine" });
                if again {
                    match jump_on(&left, &run.options, if is_whole { to + (1 << 40) } else { to }) {
                        Ok((from, _)) => assert!(from >= if is_whole { to } else { end }, "{case}"),
                        Err(error) => {
                            count(&mut tally, &format!("no second jump: {error}, after {}", short(&kind)));
                            continue;
                        }
                    }
                    left.unlock();
                }
                match Engine::open_on(left.clone(), &run.options) {
                    Ok(engine) => {
                        let found = which(&engine, &run.world, batches, batches, run.kept_since(), false, &mut Random::new(seed));
                        assert!(found.is_ok(), "{case}: {}", found.err().unwrap());
                        count(&mut tally, if again { "again: fine" } else { "opened: fine" });
                    }
                    Err(error) => count(&mut tally, &format!("{}: {error}, after {}", if again { "again" } else { "opened" }, short(&kind))),
                }
            }
            if done {
                break;
            }
        }
    }
    println!("{tally:#?}");
    let bad: Vec<_> = tally.iter().filter(|it| !it.0.ends_with("fine")).collect();
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Everything goes on while the log is copied, and the power goes. At each stop a store is made of the copy at some point, and compared. Now and then it is that one that lives on.
#[test]
fn a_store_made_of_its_copy() {
    let (mut tally, mut counts, mut all) = (Tally::new(), Counts::default(), Vec::new());
    for (house, seed) in lives(12_000_000, 150) {
        let mut two = Two::new(house, seed);
        let often = *two.run.random.pick(&[1, 4, 20]);
        for _ in 0..6 {
            let within = *two.run.random.pick(if house == House::Busy { &[100, 700, 3000] } else { &[30, 200, 600] });
            if two.run.random.one_in(2) {
                two.run.sim.crash_at(Some(1 + two.run.random.below(within) as u64));
            }
            let steps = 1 + two.run.random.below(within);
            two.live(steps, often);
            if two.run.sim.is_dead() {
                two.run.crash();
                two.begin(false);
            }
            two.run.sim.crash_at(None);
            for is_newest in [true, false] {
                two.make(is_newest);
            }
            if two.run.random.one_in(2) {
                let (is_newest, is_empty) = (two.run.random.one_in(2), two.run.random.one_in(2));
                two.go_on(is_newest, is_empty);
            }
        }
        two.run.check(Depth::All);
        two.run.close();
        counts.add(&two.run.counts);
        two.run.sim.add_tally(&mut tally);
        all.push(two.copy().counts);
    }
    println!("{counts:?}\n{tally:?}");
    let sum = |what: fn(&Seen) -> usize| all.iter().map(what).sum::<usize>();
    let seen = [("pieces", sum(|it| it.pieces)), ("files", sum(|it| it.files)), ("late", sum(|it| it.late)), ("gone", sum(|it| it.gone)), ("gaps", sum(|it| it.gaps)), ("jumps", sum(|it| it.jumps)), ("lists", sum(|it| it.lists)), ("indexes", sum(|it| it.indexes)), ("asked", sum(|it| it.asked)), ("deleted", sum(|it| it.deleted)), ("made", sum(|it| it.made)), ("bare", sum(|it| it.bare)), ("older", sum(|it| it.older)), ("lives", sum(|it| it.lives)), ("cut", sum(|it| it.cut)), ("whole", sum(|it| it.whole))];
    println!("{seen:?}");
    crate::enough!(seen.iter().all(|it| it.1 > 0), "{seen:?}");
}
