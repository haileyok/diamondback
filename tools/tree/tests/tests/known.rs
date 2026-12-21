//! Answers that the reference (packages/repo/tests) and atmos (mst/mst_test.go) have in their tests.
use cbor::Cid;
use mst::{MAX_KEY, Tree, is_key, layer_of};
use tests::{Memory, cid, layer, vectors, walk};

#[test]
fn keys() {
    let bad = "|asdf|nested/collection/asdf|coll/|/rkey|coll/jalapeñoA|coll/coöperative|coll/abc💩|coll/key$|coll/key%|coll/key(\
        |coll/key)|coll/key+|coll/key=|coll/@handle|coll/any space|coll/#extra|coll/any+space|coll/number[3]|coll/number(3)\
        |coll/dHJ1ZQ==|coll/\"quote\"|/|//|a//b|a/b/|coll/a\0|coll/a\n";
    for key in bad.split('|') {
        assert!(!is_key(key.as_bytes()), "{key}");
    }
    let good = "coll/3jui7kd54zh2y|coll/self|coll/example.com|com.example/rkey|coll/~1.2-3_|coll/dHJ1ZQ|coll/pre:fix|coll/_";
    for key in good.split('|') {
        assert!(is_key(key.as_bytes()), "{key}");
    }
    let long = format!("coll/{}", "a".repeat(MAX_KEY - 5));
    assert!(is_key(long.as_bytes()) && !is_key((long + "a").as_bytes()));
}

#[test]
fn layers() {
    let known = [
        ("", 0),
        ("asdf", 0),
        ("blue", 1),
        ("2653ae71", 0),
        ("88bfafc7", 2),
        ("2a92d355", 4),
        ("884976f5", 6),
        ("app.bsky.feed.post/454397e440ec", 4),
        ("app.bsky.feed.post/9adeb165882c", 8),
    ];
    for (key, layer) in known {
        assert_eq!(layer_of(key.as_bytes()), layer, "{key}");
    }
    let examples = std::fs::read_to_string(vectors().join("example_keys.txt")).unwrap();
    for key in examples.lines() {
        assert_eq!(layer_of(key.as_bytes()), key.as_bytes()[1] - b'0', "{key}");
    }
    assert_eq!(examples.lines().count(), 156);
    for i in 0..100_000 {
        let key = format!("com.example.record/{i}");
        assert_eq!(layer_of(key.as_bytes()) as usize, layer(key.as_bytes()));
    }
}

const VALUE: &str = "bafyreie5cvv4h45feadgeuwhbcutmh6t2ceseocckahdoe6uat64zmz454";

/// Edits a tree that goes on after each edit, and one that is opened before each.
struct Both {
    store: Memory,
    warm: Tree,
    root: Cid,
}

impl Both {
    fn new() -> Both {
        let mut both = Both { store: Memory::default(), warm: Tree::empty(), root: cid(VALUE) };
        both.root = both.finish();
        both
    }

    fn finish(&mut self) -> Cid {
        let mut new = Vec::new();
        let root = self.warm.finish(&mut new);
        self.store.blocks.extend(new);
        root
    }

    fn edit(&mut self, edit: impl Fn(&mut Tree, &Memory)) {
        edit(&mut self.warm, &self.store);
        let mut cold = Tree::open(self.root);
        edit(&mut cold, &self.store);
        let mut new = Vec::new();
        self.root = cold.finish(&mut new);
        self.store.blocks.extend(new);
        assert!(self.finish() == self.root);
    }

    fn put(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.edit(|tree, store| assert!(matches!(tree.put(store, key.as_bytes(), cid(VALUE)), Ok(None))));
        }
    }

    fn remove(&mut self, key: &str) {
        self.edit(|tree, store| assert!(tree.remove(store, key.as_bytes()).ok().unwrap() == Some(cid(VALUE))));
    }

    fn check(&self, keys: usize, root: &str) {
        assert_eq!(self.root.to_text(), root);
        assert_eq!(walk(&self.store, self.root).1.len(), keys);
    }
}

/// The keys "com.example.record/3jqfcqzm" and then each of these.
fn at(ends: &str) -> String {
    ends.split(' ').map(|end| format!("com.example.record/3jqfcqzm{end}2j")).collect::<Vec<_>>().join(" ")
}

#[test]
fn maps() {
    let tree = |ends: &str| {
        let mut both = Both::new();
        both.put(&at(ends));
        both
    };
    Both::new().check(0, "bafyreie5737gdxlw5i64vzichcalba3z2v5n6icifvx5xytvske7mr3hpm");
    tree("3fo").check(1, "bafyreibj4lsc3aqnrvphp5xmrnfoorvru4wynt6lwidqbm2623a6tatzdu");
    tree("3fx").check(1, "bafyreih7wfei65pxzhauoibu3ls7jgmkju4bspy4t2ha2qdjnzqvoy33ai");
    tree("3fp 3fr 3fs 3ft 4fc").check(5, "bafyreicmahysq4n6wfuxo522m6dpiy7z7qzym3dzs756t5n7nfdgccwq7m");
}

#[test]
fn trims_the_top() {
    let mut both = Both::new();
    both.put(&at("3fn 3fo 3fp 3fs 3ft 3fu"));
    both.check(6, "bafyreifnqrwbk6ffmyaz5qtujqrzf5qmxf7cbxvgzktl4e3gabuxbtatv4");
    both.remove(&at("3fs"));
    both.check(5, "bafyreie4kjuxbwkhzg2i5dljaswcroeih4dgiqq6pazcmunwt2byd725vi");
}

#[test]
fn splits_two_layers() {
    let mut both = Both::new();
    both.put(&at("3fo 3fp 3fr 3fs 3ft 3fz 4fc 4fd 4ff 4fg 4fh"));
    both.check(11, "bafyreiettyludka6fpgp33stwxfuwhkzlur6chs4d2v4nkmq2j3ogpdjem");
    both.put(&at("3fx"));
    both.check(12, "bafyreid2x5eqs4w4qxvc5jiwda4cien3gw2q6cshofxwnvv7iucrmfohpm");
    both.remove(&at("3fx"));
    both.check(11, "bafyreiettyludka6fpgp33stwxfuwhkzlur6chs4d2v4nkmq2j3ogpdjem");
}

#[test]
fn layers_two_higher() {
    let mut both = Both::new();
    both.put(&at("3ft 3fz"));
    both.check(2, "bafyreidfcktqnfmykz2ps3dbul35pepleq7kvv526g47xahuz3rqtptmky");
    both.put(&at("3fx"));
    both.check(3, "bafyreiavxaxdz7o7rbvr3zg2liox2yww46t7g6hkehx4i4h3lwudly7dhy");
    both.remove(&at("3fx"));
    both.check(2, "bafyreidfcktqnfmykz2ps3dbul35pepleq7kvv526g47xahuz3rqtptmky");
    both.put(&at("3fx 4fd"));
    both.check(4, "bafyreig4jv3vuajbsybhyvb7gggvpwh2zszwfyttjrj6qwvcsp24h6popu");
    both.remove(&at("4fd"));
    both.check(3, "bafyreiavxaxdz7o7rbvr3zg2liox2yww46t7g6hkehx4i4h3lwudly7dhy");
}

/// The proofs have the blocks that the reference names, and undoing the writes in any order needs no other.
#[test]
fn commit_proofs() {
    let text = std::fs::read_to_string(vectors().join("commit-proof-fixtures.json")).unwrap();
    let fixtures: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut orders = 0;
    for fixture in fixtures.as_array().unwrap() {
        let list = |name: &str| -> Vec<String> {
            fixture[name].as_array().unwrap().iter().map(|text| text.as_str().unwrap().into()).collect()
        };
        let (added, removed) = (list("adds"), list("dels"));
        let mut both = Both::new();
        both.put(&list("keys").join(" "));
        both.check(list("keys").len(), fixture["rootBeforeCommit"].as_str().unwrap());
        let before = both.root;
        for key in &added {
            both.put(key);
        }
        for key in &removed {
            both.remove(key);
        }
        assert_eq!(both.root.to_text(), fixture["rootAfterCommit"].as_str().unwrap());

        let mut keys: Vec<Vec<u8>> = added.iter().chain(&removed).map(|key| key.clone().into()).collect();
        keys.sort();
        let mut proof = Vec::new();
        assert!(Tree::open(both.root).covering(&both.store, &keys, &mut proof).is_ok());
        let sent = Memory { blocks: proof.into_iter().collect(), ..Memory::default() };
        for block in list("blocksInProof") {
            assert!(sent.blocks.contains_key(&cid(&block)), "{}: {block}", fixture["comment"]);
        }
        for order in permutations(&keys) {
            let mut tree = Tree::open(both.root);
            for key in order {
                let done = if added.iter().any(|a| a.as_bytes() == key) {
                    tree.remove(&sent, &key)
                } else {
                    tree.put(&sent, &key, cid(VALUE))
                };
                assert!(done.is_ok(), "{}", fixture["comment"]);
            }
            assert!(tree.finish(&mut Vec::new()) == before);
            orders += 1;
        }
    }
    println!("{} fixtures, {orders} orders", fixtures.as_array().unwrap().len());
}

fn permutations(keys: &[Vec<u8>]) -> Vec<Vec<Vec<u8>>> {
    if keys.is_empty() {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for i in 0..keys.len() {
        let rest = [&keys[..i], &keys[i + 1..]].concat();
        all.extend(permutations(&rest).into_iter().map(|order| [vec![keys[i].clone()], order].concat()));
    }
    all
}
