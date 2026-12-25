# Working here

How to build, test, prove and change this code, from a fresh clone. [README.md](../README.md) says what the server is and how to start it, and [ARCHITECTURE.md](ARCHITECTURE.md) which crate does what.

- [Setting up](#setting-up)
- [Building](#building)
- [Specs and contracts](#specs-and-contracts)
- [Proving](#proving)
- [Tests](#tests)
- [What the server tells whoever runs it](#what-the-server-tells-whoever-runs-it)
- [Changing the code](#changing-the-code)
- [What can hurt your machine](#what-can-hurt-your-machine)

## Setting up

You need Linux on x86-64, and

| | For |
|---|---|
| Rattle, built from its source | everything but the tests under rustc |
| Python 3 (we have used 3.14) | nearly all scripts |
| [rustup](https://rustup.rs), and `rustup toolchain install nightly-2026-08-15` | building Rattle, and the tests under rustc |
| Go 1.27 | the egress proxy, the comparison with the reference, some attacks |
| Node, and a built checkout of the [reference PDS](https://github.com/bluesky-social/atproto) | the comparison with it, and the tests of OAuth and tokens |
| Docker | `deploy/`, and the comparison with the reference |
| A checkout of cocoon with its `conformance/` folder, **which isn't public yet** | the comparison with the reference (below, ["The comparison with the reference"](#the-comparison-with-the-reference)) and `tools/perf`. All other tests go without |
| `bwrap` (bubblewrap), `setpriv`, and systemd with a session for your user (`systemd-run --user`) | whatever runs in a box, `prove.py`, and `tools/limited` |

Rattle comes first, and takes longest: its bootstrap needs four to six hours on 12 cores, and 32 GB of memory. We use its commit `3237c1496`.

```bash
git clone https://github.com/anthropics/rattle ../rattle           # beside this checkout
git -C ../rattle checkout 3237c1496
(cd ../rattle/antt && rustup target add x86_64-unknown-linux-musl)
(cd ../rattle/rattle && ./bootstrap.sh)                             # makes build/rattle, the compiler, and build/cargo/release/antt, its proof checker
```

The release `rattle-3237c1496-x86_64-linux` of this repository has what that bootstrap made, for whoever would rather not wait. It isn't an official build of Rattle's. Its `build/` goes into `rattle/build` of the checkout, and `.github/workflows/proof.yml` has its hash.

Where the scripts find things, and where they write, is in the environment (`tools/paths.sh`, and `tools/paths.py` for Python). Without these variables they take the defaults:

| Variable | What it names | Default |
|---|---|---|
| `RATTLE_REPO` | a checkout of Rattle, built as above. It is only read | `rattle` beside this checkout |
| `REFERENCE` | a built checkout of the reference PDS. Some scripts have an older name for it, `REF` or `ATPROTO`, which goes before this one | `atproto` beside this checkout |
| `COCOON` | a checkout of cocoon that has `conformance/` | `cocoon` beside this checkout |
| `DIAMONDBACK_WORK` | where builds, logs, caches and the state of test servers go. Tens of GB, and on a real disk: many systems keep `/tmp` in memory | `~/.cache/diamondback` |
| `COMPILER` | Rattle's compiler | `rattle/build/rattle` in `RATTLE_REPO` |
| `RATTLE_ENV` | a file that puts `cargo`, `rustc` and `bazel` on the `PATH`, if they aren't there already. It is read only if it exists | `$DIAMONDBACK_WORK/toolchain/env.sh` |
| `GENTLY` | words to put before heavy commands, such as `taskset -c 0-7 nice -n 19` on a machine that has other work to do | none |

**The server itself takes every variable that begins with `DIAMONDBACK_` for a setting, and doesn't start if it doesn't know one.** So start it from a shell in which `DIAMONDBACK_WORK` isn't exported.

Many scripts have variables of their own besides, which their first lines explain. `tools/check-specs.py` and `tools/check-clauses.py` ask for one more:

```bash
export ANTT_CACHE_DIR=$HOME/.cache/diamondback/antt-cache     # an absolute path, and one for each checkout
```

antt trusts what it finds in that folder, and two checkouts that differ undo each other's work in it.

**Bazel** isn't needed. Rattle's own builds and proofs go through it, and our scripts in `tools/rattle/` run the same steps without it. They read the `BUILD.bazel` files for what each crate needs.
We have had Bazel load and analyze the crates, and never run a whole build with it. It doesn't know `RATTLE_REPO`: `MODULE.bazel` looks for Rattle in `../rattle/rattle`. For another place write this line into a `.bazelrc`, your own in your home folder or one in this checkout, or give the option to a single command:

```
common --override_module=rattle=/path/to/rattle/rattle
```

Before you write any Rattle, read `skills/rattle/SKILL.md` and `rattle/docs/GUIDE.md` in Rattle's checkout, and `skills/antt/SKILL.md` before any AnTT. It isn't Rust, Lean or Agda. Never guess a library name: grep for it.

## Building

### With Rattle's compiler

`tools/rattle/compile.py` compiles the crates and the standard library, without Bazel and without a proof. `R` is the compiler:

```bash
R=../rattle/rattle/build/rattle
tools/rattle/compile.py $R --check CRATE                                     # names, types and borrows of one crate, or of `all`. No code is written
tools/rattle/compile.py $R --checked --link --optimize 3 --out FOLDER all    # the server, with checks at run time: FOLDER/checked/diamondback.link
```

The first run compiles the standard library too. After that a crate takes seconds, and the whole server less than a minute. **Run `--check` on every crate that you change.**

**Without `--checked` the program has no bounds checks,** but for what is in the Rust dialect. A mistake that would be a panic under rustc overwrites memory there. Run such a program only in a box (`tools/rattle/try.sh PROGRAM` starts one in a box and asks it a few things), and never
for visitors. With `--checked` it checks its indices and its arithmetic, and no proof speaks of it. What may be served is in [MEMORY-SAFETY.md](MEMORY-SAFETY.md).

What it finds and rustc doesn't:

- `a value that can't be dropped is lost here`: the type needs `#[derive(Drop)]`, if throwing one away is really fine. If it isn't, the compiler has found a mistake.
- In a macro, a `$name` in a clause has to be a whole path (`$grammar:path`, given `specs::Names::is_did`), and a ghost's own name can't come from an argument.
- A crate that isn't in `deps` of the BUILD.bazel isn't in scope.

**It doesn't look into contracts**: it says `ok` to a clause that names something that doesn't exist. `tools/check-clauses.py CRATE` does, and `tools/rattle/prove.py CRATE` proves them, or says what is left.

### Under rustc

Our code keeps to the part of the language that rustc accepts too, but for contracts, ghosts and a few names, which `tools/strip.py` takes out. So every crate can be tested with rustc, whose build is quick and checks bounds and overflow everywhere:

```bash
tools/rig/build.py --real store build    # the whole server, into $RIG (default: rig/build in DIAMONDBACK_WORK)
tools/rig/check-all.sh                   # the crates' own tests. NAME.. for some of them: say codec crypto token data tree net surface store visitors
```

Without `--real store` the rig puts a model in the place of the store. [tools/rig/README.md](../tools/rig/README.md) has the rest.

**A time under rustc isn't that of the program.** Rattle's has no libc, so its comparisons, copies and allocations are others. An object with many empty names took json 0.27 s under rustc because of glibc's `memcmp`, and 0.02 s in Rattle's program. So measure what matters there too: a crate of a few lines
with a `main.rt` in a copy of the tree, and `compile.py $R --link --optimize 3 --checked --out FOLDER NAME`. It takes 12 s. [PERFORMANCE.md](PERFORMANCE.md) says how requests are measured.

**How a large repository moves in** is measured with `go run -C tools/import . measure -program PROGRAM -records 1000000`: it makes a life-like repository of that size, or takes one from a file, starts the server on an empty folder, brings an account, sends the repository while others read and write, and compares the export with the file, block by block. It says how much processor time,
memory and room on the disk that took. The head of `tools/import/main.go` has all options.

## Specs and contracts

A crate's `specs/` say in AnTT what its functions promise, and the contracts in `src/` name them. Two scripts look at these with antt alone, in seconds and without the compiler:

```bash
tools/check-specs.py CRATE            # crates/CRATE/specs, with std, native, RattleGenerated.Prelude and the specs it imports of ours
tools/check-specs.py CRATE --holes    # allows ? while you work
tools/check-clauses.py CRATE.. [--planted]    # whether each contract is well formed: its names are there, and its types fit
```

Run check-clauses after every change to a contract, a ghost, a model, a type or constant that a clause names, or `specs/` of that crate or one below it. Its last line is the verdict: status 0 for `ok` and `partly`, 1 for `wrong`, 2 for `broken` (the tool can't tell).

For check-specs, go by the exit status: 0 accepted, 1 refused, 3 hit a limit, 2 if it can't check this crate (for `gzip` there is `tools/gzip/check-specs.py`). It can't check what imports `Rattle.CRATE.types` or `.crate` (the compiler generates those) nor `proofs/`, and only a little of
`Rattle.core.specs` is there. So put lemmas about your spec under `specs/Lemmas/`, or keep the spec's data types in AnTT, to have them checked this way.

"antt accepts the specs" and "well formed" mean what they say, and never "proved".

## Proving

```bash
tools/rattle/prove.py CRATE              # each function: proved, no contract, refused with its goals, out of time, or not shown
tools/rattle/prove.py CRATE FUNCTION..   # only these, with all that the compiler says of them; what they call is taken at its word
tools/rattle/prove.py CRATE --final      # `theorem` and `typing`, once every function passes
```

`proved` in its list means that the function passed a **trial**. A crate is **proved** as a library after `--final`, and only a program's verdict (`tools/rattle/verdict.py`, or `build-proved` from nothing) covers the standard library's proofs too. The first run with a compiler has the
library's contracts checked, which takes a while, and keeps them in `proving` in DIAMONDBACK_WORK (or `$PROVING`). It also makes what the crates below need. After that a run of `encoding` takes 5 s, and a function alone about as long.

All runs on a machine share six slots of 6.6 GB. **A run waits until its slot and 25 GB more are available,** so on a machine with little memory it waits for ever: change `LEAST_FREE_GB` at the top of `prove.py` there.

**A crate that `tools/rattle/proved.txt` names has no checks at run time**, neither in `compile.py --checked`'s program nor in the verdict's, and that goes for functions that are new in it as well. Only `encoding` is there: the other proved crates keep their checks, since going without made
nothing faster ([MEMORY-SAFETY.md](MEMORY-SAFETY.md)).

**What to do with a crate that has contracts and no `proofs/`:**

1. Write `proofs/Lib.antt`, the four lines below, and run `prove.py CRATE`. They name the tactic that tries each goal. Without them every goal is open, however simple
   (`prove.py` puts them in for a crate that has none, and says so). What has no loop often passes at once: `digit_of` and five others of 26 did.
2. Write `proofs/Invariants.antt` for the loops: for each `'label` what stays true at its head, and for a `while` a number that gets smaller. Run it again. Most goals about
   overflow and indices go with a good invariant.
3. Answer what is still open, one function at a time, the smallest first. Move an argument about the spec to a lemma in `specs/Lemmas/`, which `check-specs.py` checks
   without the compiler.
4. **Plant a bug in each function that passes, and see it refused.** `tools/rattle/plant.py CRATE TABLE` does it in a copy, a round of many functions at once
   (`tools/data/planted/encoding.py` is a table). If a bug passes, the contract says too little. If it's refused, look at why: `name only` in its list is no evidence, see below. `in proof` says
   that the compiler stopped at a step inside of the function's answer: read there whether the types differ by what the bug does. What one error hides from the prover is tried again
   without the others, in a round with a `+`.

If a goal is false, the code or the contract is wrong. That is what this is for, so don't weaken the contract to get it through.

**An example, `varint_encode`** (`crates/encoding`), whose contract says `out.new ≡ out.old ++ specs.varint n`:

```rattle
'more: while n >= 128 {
    out.push((n % 128) as u8 + 128);
    n /= 128;
}
out.push(n as u8);
```

Its invariant: what is written, followed by what is still to be written, doesn't change. `proofs/Invariants.antt` starts like this, and each function with a loop has its record there:

```antt
from RattleGenerated.Prelude use ThisTarget
mod invariants ⦃this_target : ThisTarget⦄ where

from Rattle.encoding.crate.given use varint-varint_encode-given
from Rattle.encoding.specs use varint
from std.List use ◌++◌
from std.Path use ◌≡◌

abbrev pub varint-varint_encode {𝓁} : varint-varint_encode-given {𝓁, _}
varint-varint_encode = record {
  more = λ now. now.out.old ++ varint now.n ≡ now.args.out.old ++ varint now.args.n;
  more-measure = λ now. now.n;
}
```

And `proofs/Lib.antt`, which also names the other files with answers:

```antt
from RattleGenerated.Prelude use ThisTarget
mod proofs ⦃this_target : ThisTarget⦄ where

pub mod Varint
pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic
```

With those two the tactic proves that nothing overflows, that the loop ends, and the `ensures`. `prove.py encoding varint-varint_encode` shows the one goal that is left, below the facts that hold there:

```
      more : { n : ℕ; out : ..; invariant : .. }            -- at the loop's head
      more-test : { is : 128 ≤ more.n; }
      push : { result : ⊤; ensures : { value : ⟦self.new ≡ self.old ++ [ value ]⟧ where .. value = (more.n % 128) + 128; }; }
      n : { result : ℕ; is : n.result ≡ more.n / 128; .. }
    goal more-preserved, line 7 : varint-varint_encode.more { .. n = n.result; out = { old = borrow-push.new; .. } .. }
```

The answer is a definition with the function's and the goal's name, in a file that `Lib.antt` names with `pub mod Varint`. Each fact is `known.` and the name that it has above:

```antt
pub varint-varint_encode-more-preserved {𝓁} : varint-varint_encode-more-preserved-goal {𝓁}
varint-varint_encode-more-preserved known =
    ap (λ them. them ++ varint known.n.result) known.push.ensures.value
      ∙ append_assoc known.more.out [ known.more.n % 128 + 128 ] (varint known.n.result)
      ∙ ap (λ them. known.more.out ++ them) (sym turn)
      ∙ known.more.invariant
  where
    turn : varint known.more.n ≡ (known.more.n % 128 + 128) ∷ varint known.n.result
    turn = varint_more known.more.n known.more-test.is known.ranges-more.n ∙ ap₂ (λ byte left. byte ∷ varint left) omega (sym known.n.is)
```

`varint_more` is the lemma for one turn, from `specs/Lemmas/Steps.antt`. With `/= 64`, `> 128` or `+ 127` in the source, the function is refused.
**The goals that came back most**, of 113 in `encoding`:

| Goal | How many | What it asks, and what usually helps |
|---|---|---|
| `returns..` | 24 | the `ensures` at one `return`. From the invariant and why the loop ended (`known.not-then-..`, or the test), by the spec's lemma for the end |
| `overflow_..`, `cast-..`, `nonzero_..`, `in_bounds-..` | 46 | arithmetic and indices. Put the bound into the invariant, and the tactic does the rest. A bound on a power of two needs a lemma |
| `CALLEE-requires-..` | 15 | what a function that you call needs. `from_utf8_unchecked` asks that all bytes be ASCII or UTF-8 |
| `LOOP-init`, `-preserved` | 16 | the invariant at the start, and after one turn: a lemma for the turn, as above |
| `LOOP-smaller`, `-settled`, `-finite` | 10 | that it ends. Give the measure |

### How to write an answer

What the errors don't tell you:

| For | Write |
|---|---|
| a function with generics or ghosts | the same signature, `pub F-GOAL {𝓁} : F-GOAL-goal {𝓁}`. They come as arguments of the definition, before the facts: `F-GOAL ghosts known = ..` |
| a clause of the function's own `requires` | `known.requires.NAME`, or `known.requires` if there is one clause without a name. A callee's second `ensures` without a name is `known.CALL.ensures.unnamed-2` |
| the ghosts that a callee takes | in `Invariants.antt`: `CALLEE-ghosts = record { symbols = .. };`, and `λ _. record { .. }` if the caller has ghosts itself |
| the rest of a `for x in items`, a range's counter and end | `now.LABEL-iterator`, `now.LABEL-counter`, `now.LABEL-end`. After a turn the counter is `(count + 1) % address_space`, and `mod-eq_of_lt` takes the remainder away |
| facts after an `if` whose two ways join | `elim known.STEP.branch [ \| inl way ↦ .. \| inr (inl way') ↦ .. ]` |
| a table, a `vec![0; n]`, SIMD | `unfolding native.List.replicate` alone on the line under the signature, for SIMD also `RattleOwnership.Slice.Masks.select_lanes std.List.zip_with`. antt's error has the exact line |
| what SIMD computed | its facts are equations between lists: `rw (known.to_array.ensures.value, known.select.ensures.value, ..)` puts them in, the last step first. Then one lemma for a lane, by trying all values: `of_all_below 32 (λ ..) refl`. See encoding's `proofs/Blocks.antt` |
| `extend_from_slice`, a slice of slices | `equal_appends` from `Rattle.core.specs.Lemmas.Traits.Clone`, `flattened` from `Rattle.core.specs.Sequences.Slice.Nested` |
| the type of a fact | `let x : ℕ = known.STEP.ensures.value in ?h`: the error prints it. `?h` in place of any part prints what is wanted there |
| many small loops over bytes | a tactic that knows more, `pub ruleset default_tactic = (with_elements, drop_next, YOUR-LEMMAS, ..)`, and invariants of the form `spec (drop now.at text) ≡ spec text`. With it most of syntax needed no answer: see its `proofs/Lib.antt` |


More, from proving `encoding` to `json`:

- In a clause that a macro writes, a `$name:path` has to be the module's real name, `specs::Names::is_did`. The alias `names` from `Lib.antt` works only in a clause's own text.
- A crate with a `static` or a constant that is computed needs `const_eval = True` in its BUILD.bazel. The contracts step says so.
- `now.out.old` is what a `&mut` holds at the loop's head, and `now.args.out.old` what it held at the call. A slice is `now.bytes.now` in an invariant, and plain `now.bytes` in a measure.
- Nothing is in scope by itself, not even `[]`, `<` or `length`. The error says which `use` to add.
- One answer that doesn't fit, whomever it is for, ends the whole step. `prove.py` leaves such an answer out, calls its function refused, and goes on. It can't do that for a lemma or
  for `Invariants.antt`: then the rest is "not shown", with the error below it.
- A clause can write `specs.Module.name` only if `specs/Lib.antt` says `pub use Rattle.CRATE.specs.Module as Module`. With `pub mod Module` alone, the contracts step refuses it.
- A capitalised name from the specs that a clause passes as an argument (`specs.Record`) is taken for a variant, unless `specs/Lib.antt` declares it itself. `pub from .. use Record` isn't enough;
  `abbrev pub Record : model.Ahead` with `Record = model.Record` is.
- **A wrong constant proves anything.** What a constant's invariant says is given to every goal as a fact. If it's false, the tactic finds the contradiction and each function that uses the
  constant passes. The goal about the constant itself fails, but only a run of the whole crate has it: `other_errors` in the last line counts such errors, and any makes the verdict `open`.
  Answering that goal with `refl`, where antt can compute it, is a second check.
- The step for one function, and every round after the first, says nothing about constants and statics. Only a run of the whole crate does.
- `derive(Clone)` and `derive(PartialEq)` can't be proved for a type that holds itself in a `Vec` (`Value`, `Json`), since the library asks them to end for every value there is. Write them by
  hand, with a clause for the trait: `crates/cbor/src/value.rt` and its `proofs/Clone.antt`. A derived `Drop` is fine. `prove.py` counts such functions as `by_trait`.
- If antt ends with a fault of its own, the run marks its cache with a file `fault`, since antt may have kept something wrong, and every later run refuses that cache. Remove the folder that the message names, and
  answer the goal by hand. The first run's output says where it was, and the later ones don't.
- A `str` constant of more than 65,536 characters can't be proved. Cut it into pieces.
- A caller can pass while what it calls doesn't. So a crate counts when all of it passes.
- `grind only (FACT, FACT, LEMMA ..)` closes most of what is left once the facts are named, and `rw (EQUATION, ..) refl` puts what a `match` found out into the spec's own `match`. The implicit arguments
  under such an elimination are often not found, so write them out: name them in the lemma (`{rest}`) and pass them.
- `open`, `some`, `no` and `padding` can't be names of variables. A numeral can't stand in a pattern. `xs ++ ys ++ zs` is `(xs ++ ys) ++ zs`. `n + 1` and `suc n - 1` don't compute, so
  use `omega` or `grind only (FACT)` there. A match on `refl` binds a variable, so state the lemma for the variable and use it with `subst`.
- A function under `where` can't call the one that it belongs to: pass it the recursive call. It isn't seen by the other clauses, its type can't have a `_`, and a `let` in it needs a signature.
- The same name from two modules clashes even if only one is used: `use walk as walk_64`. A private helper of a lemma file has to be an `abbrev`, or it doesn't unfold elsewhere.
- In a contract `Some` and `None` are the program's own, and an integer's numeral has no sign (`pos 0 ≤ℤ point +ℤ pos 400`). For "is one of them" write a spec (`specs.IsMember`) and name it in the clause.
- A local struct is a field of `now` for each of its fields in the facts (`marks-link`) and one field in the invariant (`now.marks.link`). A local that is a borrow is `now.values.now`.
- For a `for` over an iterator, `rw known.in-Some-next.is at known.next.ensures.value.lower` says what the rest was before the turn, and the same with `in-None-next` that nothing is left.
- `==` on an enum with a derived `PartialEq` is hard to unfold. `let Codec::Raw = cid.codec else { return false };` says the same and gives a fact at once.
- Counting a depth up can overflow where the limit is the caller's. Count down, with an `Option<usize>` and `checked_sub(1)`.
- Of floats, `RattleSep.Proofs.Ieee.*` and `RattleIeee.*` have the lemmas, for files in `proofs/` only.

From the parsers, json's and lexicon's `load`:

- **Cut a long function into parts before you prove it.** `settle` became `latest`, `ordered`, `first_places` and `by_key`, `load` 15 functions, and the tactic then closed most goals of each by itself. A
  struct with a `&mut` inside is hard to give a contract, so pass what it holds as arguments.
- For the turn of a parser's loop, write one lemma over the readers that takes the pieces of `known` (`item_read`, `member-read` in json's `specs/Lemmas/Document.antt`). Each goal's `known` is another type,
  so a lemma can't take `known` itself.
- If the spec leaves free how something is done, promise what its callers need and check that at run time. `load` sorts, and `are_apart` then looks whether each name is below the next. The proof needs
  nothing of what the sort says.
- A lemma whose type goes by an `abbrev` that hides its arguments ends in "can't infer the .all component". Make those arguments explicit.
- An invariant or an answer for a generic function that touches a `String` starts with `⦃the-string-String-read : string-String-read-Hidden {𝓁}⦄ →`, before the generics. It's from `Rattle.std.contracts`.
- `A × B × C` has the parts `.0`, `.1` and `.2`, not `.1.0`. `from X use Members` fails if `X.Members` is a module: import from the module that declares the item.
- `prove.py CRATE FUNCTION` shortens the facts. The whole goal is in `CRATE.only-FUNCTION.log`, in the folder that it writes to.

From the store's files (table.rt, files.rt, tail.rt):

- **Join the theorems before you call them done.** Two that were proved each for itself had premises that no real batch fulfils together: the bytes that `decode` reads aren't those that `encode` wrote, since the log fills in a position in between. Only
  the proof that uses both showed it. For each premise ask who fulfils it, and prove that they do.
- **A promise that says nothing makes others say nothing.** `DiskFile::read` promises `gave .. at bytes`, and for Linux's file `gave` is `⊤`. A contract of the form "these bytes came, and if they are right, the answer is" can then be met with other bytes. It means
  something only because the function is generic, and so was proved for every `gave`. Say such a thing where the contract stands.
- **`==`, `<` and `.cmp` have a contract only in a file with `#![dialect(Rattle)]`.** In a file of the Rust dialect, `==` on arrays or slices promises nothing at all. Move the comparison into a small function in a file that has the dialect, as `is_cid` in table.rt. An enum's or a struct's derived
  `PartialEq` promises nothing in either: use `matches!` or a `match`.
- antt has no `with` and no `(e : T)`. Match on the `Bool` below `cond` in a helper under `where`, and write `let x : T = e in`. An `abbrev` can't stand under `where`, and a signature there names one thing. A helper that a type uses has to be an `abbrev` at the top.
- A definition sees only what stands above it. All clauses of one need the same number of patterns. A constructor takes no `pub`, `data` as a name is `«data»`, and a record's field can't be named like one of its parameters.
- `native` `+` and `-` compute only with numerals: in a lemma's statement write `suc k`, not `k + 1`. For `x % address_space target` first put 2 ^ 64 in with `subst .. known.wide_words.address_space`, then `omega`.
- "Can't infer" at a lemma about `front ++ part ++ rest` comes from `++` having computed. Give it the lists by name. A `_` in a term isn't found out by what comes later either.
- A closure without a contract still has one fact, `post .. .lower.self-returns`, the equation for its result.
- A second `ensures` with a name renames the goals of all of them to `returns-NAME-..`. Name them all from the start, or none.
- Try the tactic first. Of the small functions of table.rt it did six by itself, and most later clauses of tail.rt.

### What a refusal is worth

- **A refusal can mean nothing.** Goals and facts are named after the conditions in the source, so any new text in an `if` or `while`, a right one too, leaves the answers with names that
  are gone. Plant what leaves the conditions alone (`^ 1`, `% 2^(n+1)`, another slice), and see that a goal fails by what it says. An answer can also misfit only because it was written for
  the old form, so ask yourself what the contract says of the bug: is it false now?
- A planted bug that adds or removes a call says little, since the facts after it change their names. Change a constant or an argument.
- A bug in a constant that the compiler computes reaches all who use it. Plant it in a round of its own, or it answers for the others.
- **"Refused" alone doesn't show that a contract catches a bug.** After a change that does the same as before (`2 + line_end` for `line_end + 2`), five of seven were refused in `http_wire` as well: the proof had only lost the shape that it expects. So a bug counts as caught by the proof only if the
  function's own contract is false for it, with values that show it: antt names some, or a tool evaluates the contract at real calls (`tools/tree/contracts`, `tools/tree-specs/planted/noticed.py`). Plant some harmless changes beside the bugs, and write down how many of those were refused.
  That a bug passed always says something.

What the proofs refused of harmless changes, by where the tables are from:

| | Harmless | Refused | Only names |
|---|---|---|---|
| json, below `value` | 10 | 3 | 0 |
| json, `value` and up | 12 | 7 | 2 |
| json, members.rt and error.rt | 17 | 4 | 1 |
| lexicon | 12 | 0 | 0 |

Why they differ hasn't been looked into, and the samples are small. Lexicon has less that can lose its shape: 141 definitions in `proofs/` for 81 functions, where json has 434 for 96.

**Try the planted bugs on the tests too**: `tools/data/mutants.py --planted CRATE TABLE.. [--sample N]` runs the tests of json or lexicon with each bug of plant.py's tables. A bug that both miss is a hole in both. One
that only the proof refuses needs a value for which the goal is false, or it was no bug: of json's 166, two changed nothing. That a test under rustc fails with a bug says that the tests catch it, and is counted apart: a test can ask for more than the contract does.

### What is behind a lock

`crates/store/src/shared.rt` and `specs/Shared.antt`. A `Mutex`'s contract says nothing of what it holds. `KeyedMutex<T>` with `Element<A>` does, and Rattle's `tests/programs/keyed` has small examples:

- **What one has to believe: nothing that wasn't believed before.** The library proves both contracts, in `rattle/library/std/proofs/Concurrency/Sync/Keyed.antt` and `rattle/library/core/proofs/Concurrency/Algebra.antt`, and neither has an axiom. `unsafe impl Algebra` is what the language asks
  for. It takes nothing on trust: that the parts compose by the algebra's laws is a goal at each `new`, `split` and `join`. What stays to be read by people is the contract, as everywhere.
- The parts are an invention for the proofs and take no room. The writer has one, the value behind the lock has one, and each reader has one, and what fits together is what one of them may conclude about the others. `Part` in `specs/Shared.antt` says for one
  writer and many readers of snapshots what each knows.
- **Under the lock nothing can be had out of it but by `with(closure)`,** so there is no guard to forget. The closure needs a contract of its own. `prove.py` lifts the goals of a closure whose contract has several clauses: answer with
  `record { lower = record { key = ..; .. } }`, and read `known.requires.lower.NAME`.
- A function that takes such a closure is generic. Begin its answer with `generics known`, and name what the closure promises `generics.F-FnOnce.post work arguments result`.
- **Only a `&mut` of an `Element` says what it is.** So a reader who has only a `&` needs a lock of its own around its part. Nobody else ever waits for that one as long as no two threads share a reader, and it costs an uncontended lock.
- The closure's contract sees only what the closure takes along. A planted bug that no longer names a parameter doesn't get as far as its goals, and says nothing.
- A panic ends the process in Rattle, so nobody finds what a panic under the lock has left. Under rustc, in our tests, the stand-in (`tools/ghosts.rs`) panics for the next one too.

## Tests

`tools/rig/check-all.sh` runs the crates' own tests, under rustc. Each part has a script of its own too: `tools/codec/check.sh` (encoding, hash, cbor, car), `tools/crypto/check.sh` (hash, curve, password), `tools/token/check.sh`, `tools/space/check.sh`, `tools/data/test.sh` (syntax, json, lexicon),
`tools/tree/run.sh` (mst, repo), `tools/net/build.sh` (http, http_wire) and `tools/surface/check.sh` (server, oauth, diamondback). Two aren't in check-all: `tools/gzip/check.sh`, and `crates/store/tools/build.py WORK`, the store's tests on a simulated disk that crashes. Of the store check-all's `store` runs what INTERFACES.md promises, on a model of the store in memory. `tools/rig/build.py --real store test -p rig_tests` runs the same on the real one.

### The server as a program

```bash
tools/rig/build.py --real store build    # rustc, into $RIG
tools/surface/life.py                    # one account's whole life, with kills between the scenes. It prints how many checks there were
tools/surface/pieces.py                  # a repository that comes in pieces past a proxy that takes no large ones, with kills, and lines that break off. 1 minute
tools/surface/large_blobs.py              # videos of up to 300 MB that go into files as they come: 32 kills, what they take of memory, a backup and a restore with one, more at once than there are places, and eight slow ones. 3 minutes
tools/surface/packed.py                   # what is small on its way and becomes 300 MB: uploads, repositories, spaces, JSON, blobs that are fetched, answers and what is passed on, from several accounts at once, with the memory for each. 1 minute
tools/surface/crawl.py                   # whom the server asks to read its firehose, and that nobody waits for the answers. 1 minute
tools/surface/relays.py [--other PROGRAM] [--minutes 45]   # how long a relay stays away that has lost us, with strangers at the firehose and without, beside another program. 75 minutes for all scenes
tools/surface/relays_attacks.py PROGRAM --older OLD   # what strangers, kills, restarts and an older program do to that. 12 minutes
tools/surface/pull.py                    # an account that one server of ours fetches from another, with kills, breaks and a stop. 1 minute
tools/surface/older.py OLD NEW           # what a program from before there were spaces leaves of them, and the newer one after it
tools/surface/yubikeys_attacks.py PROGRAM [--older OLD]   # what somebody tries who has only the password, a stolen key, or a way back to an older program. Exits with 1 if anything of it works
tools/surface/yubikeys_epochs.py PROGRAM --older OLD [--only NAME]   # tokens from a server that went on without a copy, in every order of an update, a way back and an update again. 2 minutes
tools/surface/yubikeys_mends.py PROGRAM --older OLD [--only NAME]   # the same with a key that goes, a copy that comes back, kills at the start, and a file that is gone. 3 minutes
tools/surface/yubikeys_walks.py PROGRAM --older OLD --middle MIDDLE [--walks N] [--seed N] [--begins new|mid] [--only NAME]   # back and forth at random between three programs and copies of the data. MIDDLE is 45fa4b8, which knows keys and not the marks. "KNOWN" is what nothing can see (docs/DOCKER.md, "Back"). 5 minutes
tools/surface/yubikeys_release.py PROGRAM --older OLD --middle MIDDLE [--only NAME]   # the first start on the data of the program in use, MIDDLE, and what an operator does with a shut account
tools/surface/yubikeys.py PROGRAM [--older OLD]   # signing in with YubiKeys, and a stand-in for Yubico. 10 s. OLD is a program from before there were any
tools/surface/dids.py --directory DID_METHOD_PLC   # DIDs, handles and keys against the PLC directory's own server (its checkout, built): owners, the operator, another address, another rotation key, kills
tools/surface/agents_attacks.py --directory DID_METHOD_PLC   # what somebody tries who may not make one, what an agent tries, and many at once beside other writes and kills
tools/surface/agents.py --directory DID_METHOD_PLC [--older OLD]   # accounts for automated agents, against the same: a kill between the directory and the store, a restore, and a program from before there were any
tools/surface/goat.py --directory DID_METHOD_PLC   # what an owner does with goat, against the same. In a network of its own: it says how
tools/moves/run.py PROGRAM               # accounts that move, with the tools that people use: tools/moves/README.md
docker/rehearsal/rehearse.py             # the compose project of docs/DOCKER.md, from an empty folder on, in the same network: the top of the file says what it wants. Twenty minutes
tools/reference-tests/run.py PROGRAM     # the reference's own tests, asked of this server: tools/reference-tests/README.md
REFERENCE=CHECKOUT tools/moves/spaces.py PROGRAM   # a space between the reference PDS and us, read by the reference's own client library, with kills, and moved from one to the other. 3 minutes
tools/oauth/library.py                   # apps that sign people in, by the reference's own client library. 10 s
tools/oauth/browser.py                   # the sign-in page in Chromium, and other sites that try to use it. 20 s
tools/oauth/library.py --slow 230        # files that take longer than an app's proof is good. 4 minutes, and nearly nothing for the processor
tools/oauth/makers.py [NAME..]           # the same for accounts of automated agents
tools/oauth/crawls.py [NAME..]           # the same for what relays are asked, and when
tools/oauth/touches.py [NAME..]          # mistakes planted into the checks for YubiKeys, which the tests have to notice
tools/surface/races.py BINARY            # what the operator does to an account against what others do at the same moment, for the two builds of tools/rig/races.sh
```

The two of tools/oauth make a box for themselves (bwrap, a network with nobody else in it, one folder to write), so `--binary` may also name a program that Rattle's compiler made. `library.py` needs Node and the reference's built client library: `OAUTH_LIBRARY` or `--modules`
names the `node_modules` that has it. `browser.py` needs those, `openssl`, and Playwright's Chromium in `~/.cache/ms-playwright`. Each says how many of its checks went as expected, and exits with 1 if one didn't.
`--slow` is for whoever changes crates/http, `Pds::admit` or what a proof goes through.

**To try a race from outside, use `tools/rig/races.sh`:** it builds the server with a pause of up to 25 ms before each batch, and the same without a look at what a batch expects. Your test has to fail with the second one first, or it says nothing.

Run all but `--slow` after every change to crates/server. [tools/rig/README.md](../tools/rig/README.md) has the longer ones, such as `crash.py`, which kills the server again and again under load, and `tools/net/attack/` has hostile clients. **Without `--real store` the rig puts a model
in the place of the store**, also for the scenarios of `tools/rig/conform.py`, so say which of the two you used.

### Backups

```bash
tools/rig/build.py --real store build && tools/rig/crash/plants.py small
tools/rig/build.py --real store test -p rig_tests -p backup -p cipher        # formats, names, which objects go, and a small store that comes back
tools/backup/kills.py --binary $RIG/../plants/small                          # kills under load, a restore after each, and a consumer that follows the firehose over it
tools/backup/plants.py short-log && tools/backup/kills.py --binary $RIG/../plants/short-log --rounds 5 --seconds 60 --longest 20000 --accounts 8 --keeps   # the same with the real limits, where a file of the log becomes several larger pieces
tools/backup/plants.py tiny && tools/backup/kills.py --binary $RIG/../plants/tiny    # the same with every limit that is built into the backup made small
tools/backup/after.py                                                        # accounts that have moved away since, sessions, and what others hear
tools/backup/rot.py                                                          # damages and removes one object after the other
tools/backup/stranger.py                                                     # a bucket whose answers are a stranger's, and whether the server is still there
tools/backup/unread.py --binary $RIG/../plants/small                         # a blob, an account's file or a checkpoint that this server's disk doesn't give: 8 minutes
tools/backup/plants.py hasty && tools/backup/kept.py                         # accounts that can't be read while days pass and old things go, and how they come back: 8 minutes, only with rustc's program
tools/backup/coming.py --import TOOL                                         # an account that brings 84 MB while the backup is slow, and a machine that is lost meanwhile. TOOL: go build -C tools/import -o TOOL .
tools/backup/plants.py aged && tools/backup/many.py --binary $RIG/../plants/aged   # a bucket with two million objects: time and memory
tools/backup/rare.py                                                         # two servers that begin at once, and a gap in the log that a server was mending when it was killed
tools/backup/clocks.py                                                       # sets the server's clock back and forth, also while the backup is away: 8 minutes, only with rustc's program
tools/backup/stores.sh $RIG/../plants/small minio garage seaweedfs           # the same with buckets that others have written, in containers
tools/backup/bucket.py --fail 0.05 --stall 0.01 --late 0.1 --lose 0.05       # a bucket that does what buckets do, for kills.py --store http://127.0.0.1:9000/bucket
tools/backup/bucket.py --late 0.4 --late-seconds 8                           # one whose answers often come later than our server waits, and what was sent is there all the same
tools/backup/plants.py && tools/backup/mutants.py                            # servers with faults that kills.py has to find, and faults that the crate's tests have to
tools/backup/large.py --binary PROGRAM                                       # 1,000,000 records and 5,000 blobs: time, memory, and what others notice
```

`cipher` and the signatures of requests are compared with vectors that OpenSSL and Amazon's library for Python have made (`tools/backup/vectors.py`, `signatures.py`).

### The comparison with the reference

**You can't repeat these runs yet.** They need the conformance harness of cocoon, a PDS in Go, and that isn't published: [github.com/haileyok/cocoon](https://github.com/haileyok/cocoon) has no `conformance/` folder so far. `conformance/run.sh`, `tools/rig/conform.py`, `tools/rig/round.sh`,
`tools/perf/run.sh` and, in `tools/surface/`, `admin.py`, `apps.py`, `appview.py`, `bodies.py` and `elsewhere.py` need it. The results of our runs are in [RESULTS.md](../conformance/RESULTS.md) and [PERFORMANCE.md](PERFORMANCE.md).

`conformance/run.sh diff SERVER` sends the same requests to the reference PDS and to ours, and shows every difference. [conformance/README.md](../conformance/README.md) says what it needs and how it works. The scripts `apps.py`, `admin.py`, `bodies.py` and `appview.py` in `tools/surface/`
compare what the harness doesn't ask for.

### A build with a proof

```bash
tools/rattle/build-proved COMMIT FOLDER     # the program of a commit with its verdict, from nothing
tools/rattle/try-proved FOLDER OUT          # every test of the whole server, on that very file. Two hours
```

[MEMORY-SAFETY.md](MEMORY-SAFETY.md) says what the verdict means, and has the quicker steps for a single change. **A verdict is about one program. So before a changed `crates/*/src` is published, run `build-proved` on it and put its row into that page:** otherwise the page and the README claim a proof for sources that have none. Its last lines have to say `allowed` for the calls, too.

**None of the tests in `tools/` and `conformance/` talks to a real PDS, relay, PLC directory or AppView.** All of these are stand-ins, on loopback or in a container without a way out. Keep it so: what goes to the real PLC directory can't be taken back.

### On GitHub

- `.github/workflows/tests.yml` runs `tools/rig/check-all.sh` for each pull request and for `main`.
- `.github/workflows/proof.yml` runs `tools/rattle/build-proved` for `main`, and for pull requests that change `tools/rattle` or the workflow. From `main` the image with that program goes to `ghcr.io/haileyok/diamondback`. Nothing is deployed by it.

What takes the reference or a long time isn't there: the comparison, `try-proved`, and `docker/rehearsal`.

## What the server tells whoever runs it

**`say!` of crates/say, and nothing else.** It takes what `eprintln!` takes, and needs `use say::say;` and `"//crates/say"` in the BUILD.bazel. `eprintln!`, `println!` and `dbg!` panic when they can't
write, and a panic ends the server: a full disk would do it, or a log whose reader has gone, and with a reader that reads nothing the server would wait for ever. `say!` loses the line then.
`tools/rig/check-all.sh say` fails when one of the others is anywhere in crates/*/src, and `tools/rig/ends.py log` tries eight kinds of a broken standard error.

- One call is one line: a line break or another control character in it becomes a space, and after 4 KB it is cut.
- Never a token, a password, a mail address or a visitor's address. A DID may be in it.
- Whatever a stranger can cause again and again gets counted and said once in a while, as in crates/server/src/refusals.rt. In `deploy/` the log keeps 40 MB, and the oldest lines go first.

## Changing the code

- **[INTERFACES.md](INTERFACES.md) is the contract between the crates.** Adding an `ensures` breaks nobody. A changed signature, or a `requires` that callers have to prove, does: change that file with it, and all who call.
- **Hash maps get a random seed:** `HashMap::with_hasher(RandomState::new())`. `HashMap::new()` has a fixed one in Rattle's std, and visitors choose many of our keys. `tools/check-maps.py` finds the
  others; where nobody outside can aim at a key, say so at the field and add it to the list in that script.
- **For a crate that counts as proved** ([STATUS.md](STATUS.md) has the list) `prove.py CRATE --final` has to have run on the very source that you commit, not on the one from before.
- **Before a commit the whole tree has to pass `compile.py $R --checked --check --out FOLDER all`,** which takes a minute. It isn't the same as the plain check, or as a crate's trial: there our modules are in the Rust dialect, but for the crates
  in proved.txt, and that dialect refuses some code that plain Rattle takes. `tools/rattle/verdict.py --contracts` takes two minutes and finds what this doesn't: whether the compiler takes the copy that a verdict is made of.
- **After a change to a crate,** `tools/rattle/safety.py CRATE` has to say that nothing is left ([MEMORY-SAFETY.md](MEMORY-SAFETY.md), "How to check it").
- **Before you merge two branches, `tools/clash.py HEAD BRANCH`** says whether both sides took the same name for two things, such as a row's key, a route or a setting. Git merges that without a word. "Nothing" from it isn't a review, its first lines say what it can't see.
- **A test is only as good as what it notices.** Plant a bug and see it fail.
- Test against vectors made by another implementation. Our encoder agreeing with our decoder proves little.
- Tests of time compare with an absolute limit, several times away from what both the right and the wrong version take, in CPU time where that's possible, or they count steps. On a busy machine a ratio of two times has missed a quadratic loop, and refused the right code.
  The comment says what each version takes.

**Words.** "Written", "passes under rustc", "compiles with rattle", "passes its vectors" and "proved" are five different things, and [STATUS.md](STATUS.md) keeps them apart. A function that `prove.py` calls `proved` "passes its trial". A crate counts as proved only after `--final`, with no
axiom, and once a planted bug was seen to fail.

## What can hurt your machine

- **What may go on for ever gets a limit: `tools/limited COMMAND`** (16 GB and ten minutes; `-m GB`, `-t SECONDS`). That is every run of a planted bug or a broken version, every fuzzer,
  and every first run of new code: a planted bug has taken 135 GB in a test. A script puts it around each command that it starts, not around itself. Status 137 (memory) and 124 (time) say that the run was ended, so count them apart: that isn't a test which caught something.
- **Whatever opens thousands of connections gets a loopback of its own**: `bwrap --dev-bind / / --unshare-net --unshare-pid --proc /proc --die-with-parent COMMAND`, under tools/limited.
  Linux remembers each connection of the whole machine for up to two minutes, often 262,144 at most, also those on 127.0.0.1, and beyond that no program on it gets a new one, not even to look up a name. `cat /proc/sys/net/netfilter/nf_conntrack_count` says how many there are.
  Without `--unshare-pid` a killed bwrap leaves its COMMAND running. With it PIDs are small and come again, so name no file in a shared folder after one. The tests in `tools/net/attack/` do this themselves, or refuse to start.
- **Proving and building take much memory.** `build-proved` needs 8 GB and waits until 30 GB are available. `prove.py` runs up to six processes with 6.6 GB each.
- **A program of Rattle's compiler without `--checked`** can do anything if there is a mistake in our code. Only in a box.
