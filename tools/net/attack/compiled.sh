#!/bin/bash
# tools/net/attack/compiled.sh COMPILER FOLDER [--optimize 3] [--checked]: has Rattle's compiler make the server that fuzz.rs attacks, FOLDER/server, and the client that posts/main.go
# starts, FOLDER/posting. FOLDER keeps what was compiled, so a second run is quick.
# They run only in the box of boxed.sh, which says how: outside of it they refuse to start.
set -e
here=$(cd "$(dirname "$0")" && pwd); ours=$here/../../..; compiler=$(realpath "$1"); mkdir -p "$2"; to=$(realpath "$2"); shift 2
rm -rf "$to/tree" "$to/server" "$to/posting"; mkdir -p "$to/tree/tools/"{rattle,clauses} "$to/tree/crates/attacked/src" "$to/tree/crates/posting/src"
cp "$ours"/tools/rattle/{compile.py,checked.py} "$to/tree/tools/rattle/"; cp "$ours"/tools/clauses/*.py "$to/tree/tools/clauses/"; cp "$ours"/tools/{strip,paths}.py "$to/tree/tools/"
. "$ours/tools/paths.sh" # what is beside the checkout isn't beside the copy
crates="encoding hash http_wire http"
# --checked refuses a list that names a crate which isn't in this tree.
grep -E "^(#|(${crates// /|})(::|[[:space:]]|$))" "$ours/tools/rattle/proved.txt" > "$to/tree/tools/rattle/proved.txt"
made=$to/made; [[ " $* " != *" --checked "* ]] || made=$to/made/checked
for crate in $crates; do cp -r "$ours/crates/$crate" "$to/tree/crates/"; done
cp "$here/handler.rs" "$here/attacked.rs" "$to/tree/crates/attacked/src/"
cat > "$to/tree/crates/attacked/src/main.rt" <<'M'
#![dialect(Rust)]
mod handler;
mod attacked;
mod boxed;
fn main() {
    boxed::check();
    let args: Vec<String> = std::env::args().skip(1).collect();
    attacked::serve_alone(args[1].parse().unwrap(), args[2].parse().unwrap());
}
M
cp "$here/posting.rs" "$to/tree/crates/posting/src/"
cat > "$to/tree/crates/posting/src/main.rt" <<'M'
#![dialect(Rust)]
mod posting;
mod boxed;
fn main() {
    boxed::check();
    posting::main_of(std::env::args().skip(1).collect());
}
M
for name in attacked posting; do
cat > "$to/tree/crates/$name/src/boxed.rs" <<'M'
/// What Rattle's compiler made runs only in a box without a network, and only boxed.sh sets this.
pub fn check() {
    if std::env::var("BOXED").is_err() {
        eprintln!("this was made by Rattle's compiler and runs only in the box of tools/net/attack/boxed.sh");
        std::process::exit(2);
    }
}
M
cat > "$to/tree/crates/$name/BUILD.bazel" <<B
load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "$name",
    deps = [
        "//crates/http",
        "@rattle//library/std",
    ],
)
B
done
"$to/tree/tools/rattle/compile.py" "$compiler" --out "$to/made" --jobs 4 --link "$@" attacked posting || { head -c 6000 "$made"/{attacked,posting}.*.log; exit 1; }
cp "$made/attacked.link" "$to/server"; cp "$made/posting.link" "$to/posting"
