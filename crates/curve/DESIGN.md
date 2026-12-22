# curve: what is proved, and what is tested

**curve isn't proved.** Of its 173 functions 134 pass their trial, 23 are open and 16 have no contract. The
last line of `tools/rattle/prove.py curve`:

    verdict: open crate=curve functions=173 proved=134 by_trait=0 no_contract=16 refused=23 out_of_time=0 not_shown=0 derived=28 derived_open=0

Whoever changes one of these numbers changes this file with it.

## What can be said of a signature

`PublicKey::verify` accepts a signature exactly if the equation of FIPS 186-5, 6.4.2, holds and s is the lower of its two values
(`specs/Ecdsa.antt`), **provided that the functions below return what their contracts say**. That they do is tested, and not proved.
They are the arithmetic of points: the multiplication by a number, the sums of two points, and the inverses.

`PreparedKey::verify_malleable` says the same of a signature as `PublicKey::verify_malleable`, from a table of the key's multiples. That rests
on two more of them: `rows_of` makes the table, and `multiply_prepared` reads it.

The rest passes its trial: the limbs, both fields and the numbers modulo the order but for their inverses, RFC 6979's nonces, DER, SEC 1,
did:key, the tables of the base points, and the steps of signing and verifying around the arithmetic of points. A trial takes what a
function calls at its word, so none of it is more than its callees are.

By their trials all 173 are safe: no index is out of range, no sum overflows, and no callee gets what its `requires` excludes. The one
exception is under `SecretKey::public` below.

## The 23 that are open

| Functions | Not proved | What it takes |
|---|---|---|
| `Modulus::invert`, `Fe::invert` of both curves | that the result is the inverse | That the four moduli are prime, and Fermat's little theorem. `specs/Lemmas/Primes.antt` has the theorem, and a test for primes. The moduli haven't been put to it |
| `to_affine`, `all_to_affine`, `has_x`, `lift` of both curves | what they return | The same. For `lift` also that no point has order 2, and that a number without this root has none |
| `double`, `add`, `add_affine` of both curves | that the sum is that of the points, and is on the curve | That the complete formulas of Renes, Costello and Batina are the five rules of SEC 1. They need that no point has order 2 |
| `group::multiply_base_unsigned`, `multiply_both`, `multiply_prepared`, `multiple_x`, `rows_of` | that the result is the multiple, or those of a row | That addition on the curve is associative, and what `Group` doesn't say yet: that the base is on the curve and has order n |
| `SecretKey::public` | that its abort is never reached | That no multiple of the base below its order is infinity. **So its freedom from panics rests on a known theorem that isn't proved here** |

Associativity is a known theorem. AnTT's port of Mathlib has it, but rests on axioms (`lem`, `ac`, `eps`), and our proofs take none.

## The 16 without a contract

- The 13 functions of `inverse.rt`. They only guess an inverse. `Modulus::invert` multiplies the guess with the number, and takes
  Fermat's power if that isn't 1. So a mistake there costs time, and never gives a wrong inverse.
- `multiples_of` and `pick` in `group.rt`: a table of eight multiples, and the reading of one of them for a secret number. What they give is a
  part of `multiple_x` and `multiply_both` above.
- `==` of `PublicKey`. What it says stands beside the specs, in `specs/Impls.antt`.

## What the tests compare

`tools/crypto/tests/curve.rs`, with rustc: signatures, keys and verdicts of the reference's own library, signatures that Go made, RFC
6979's, atproto's own fixtures, and numbers that Python's integers worked out. Tests show that these cases are right. They say
nothing about the others.
