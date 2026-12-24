# factor

Whether a password is enough to get in, and what a YubiKey's touch has to be if it isn't. What the owner of an account sees of it is in [SURFACE.md](../../docs/SURFACE.md), "YubiKeys", and what the server does around it in
[server/DESIGN.md](../server/DESIGN.md), "YubiKeys".

## Two functions

`decide` takes all that is known of a sign-in and says what comes of it. `judge` says what an answer from Yubico is worth. Both only compute: they have no clock, no lock, no store and no network. A caller

1. gathers the facts: which password it was, the account's keys, whether this server is set up, whether there were too many wrong codes, and what was sent;
2. calls `decide`. If that says `Ask`, it asks Yubico, has `judge` look at what comes, and calls `decide` again with it;
3. for `In(pass)` writes down the use of the key (`spend`) and starts the session, in one step of the store.

`Pass` has private fields, can't be copied, and only `decide` makes one. In the server, what starts a session takes a `Pass`. The same goes for `Answer`: only `judge` makes one that says anything, so nobody can hand `decide` an answer that wasn't checked.

`enrol` is for a key that is to be added.

## What is proved

[specs/Promises.antt](specs/Promises.antt) is to be read. It says, of `decide` and `judge` as [specs/Deciding.antt](specs/Deciding.antt) writes them down:

| Claim | In words |
|---|---|
| `OnlyWithATouch` | An account with a key never lets anybody in by its own password, unless what was sent is an OTP of one of its keys, Yubico confirmed that OTP, and its count is higher than that of any that was used here |
| `OnlyWithYubicosYes` | What confirms it is an answer with Yubico's signature that names this OTP and this question's nonce and says OK |
| `OnlyOnce` | Once the use is written down, the same OTP lets nobody in again |
| `NotWithoutSettings`, `NotWithoutAnAnswer` | That holds too if the server isn't set up for YubiKeys, and if no answer came |
| `TellsNothing` | Without the right password there is one result for all accounts, with keys or without |
| `OnlySigned`, `OnlyAboutThis`, `ConfirmsOnlyAYes` | An answer with another signature, about another OTP or to another question is worth nothing |
| `OnlyKeysThatWork` | A key is added only if Yubico confirmed a touch of it, if the account doesn't have it yet, and if it is at most the fifth |

The contracts in `src/` say that the program computes these very definitions, HMAC-SHA-1 among them (`crates/hash`). There are no axioms. `Lemmas/Examples.antt` has somebody who does get in, with an answer that Python signed, and five statements that go
a little too far, proved false: that nobody gets in, that the password is enough, that any YubiKey will do, that the right words are enough without the signature, and that app passwords need a touch.
Each of 29 bugs that we planted was refused by the prover (`tools/data/planted/factor.py`).

**An answer that says no may lack the OTP and the nonce.** Yubico leaves out what it couldn't read. Such an answer still has to be signed, mustn't name others, and can only mean "wrong code".

## Where the proof ends

What follows is done by the server, and is tested, not proved:

- **The facts.** That the password was compared rightly is a contract of `crates/password`. That these are all of the account's keys, that they are this account's, and that a row that can't be read stops the sign-in, is the server's to get right.
- **Two sign-ins at once.** `OnlyOnce` speaks of one after the other. That the second one sees what the first has written, or is refused by the store and tried again, is a condition on the batch (`expect`).
- **The store.** What it promises is in [store/DESIGN.md](../store/DESIGN.md).
- **Reading Yubico's answer.** The server cuts it into lines and decodes the signature. A mistake there can't make a wrong answer right, since the signature is computed over the very fields that are looked at. But the values must not have a `&` in them, or two lists of fields
  would have one signed text. The server refuses those.
- **The nonce and the secret.** That each question has a nonce of its own, and that the secret is Yubico's.
- **That everybody asks.** Rust's private fields see to that, in all that compiles. That each way in takes a `Pass` is in the types of the server's functions.

And that a YubiKey can't be copied, and that Yubico says the truth, is up to Yubico.
