# Tokens: our rules, and what attackers try

The vectors are what other programs say of the same tokens: bluesky-social/atproto at 941254a, with `packages/pds/src/auth-verifier.ts` for session tokens (jose 5.1.3
checks them there) and `verifyJwt` in `packages/xrpc-server/src/auth.ts` for service tokens. The names under "Vectors" are the labels in `vectors/token/reference.txt`. Only the PDS holds the
secret that session tokens are made with, so what is said of them below matters only if it leaks.

## Our rules

A token has to be right for the reference, and for these rules as well. So nothing passes here that the reference refuses for how it is written or signed.

| Rule | Why | Answer | Vectors |
|---|---|---|---|
| **`alg` has to be exactly the key's algorithm**, and has to be there | What the header says never chooses how a signature is checked, and a header that says something else, or nothing, wasn't made for this key. | `WrongAlgorithm` | `alg_empty,_signed` |
| **base64url has to be canonical**: its own alphabet, no `=`, no bits left over, nothing else in between | So a part of a token has one text only, and whoever compares texts, or keeps a digest of one, isn't fooled by another text for the same. | `Malformed` | `signature:_padded`, `signature:_other_spare_bits`, `signature:_the_other_alphabet`, `signature:_a_star_in_the_middle`, `header:_one_=_behind,_signed`, `claims:_a_line_end_behind,_signed`, `a_space_behind`, and others of their kind |
| **Session tokens are HS256 only** | We sign no others. | `BadSignature`, as the MAC of HS384 or HS512 has another length | `HS384,_signed_so`, `HS512,_signed_so` |
| No `crit` in the header | Who doesn't know what `crit` lists has to refuse the token (RFC 7515, section 4.1.11), and we know no such thing. | `Malformed` | `crit_unknown,_signed`, `crit_empty,_signed`, `crit_null,_signed`, `crit_b64,_which_is_true,_signed` |
| 16 KB at most | Anybody can send one, and it is read before its signature is checked. No honest one comes near that. | `Malformed` | `16384_characters`, `16385_characters`, `a_very_long_token` |
| At most 34 containers inside of each other | As above. Nobody nests claims, and reading takes stack for each level. | `Malformed` | `claims_34_deep,_signed`, `claims_35_deep,_signed`, `header_35_deep,_signed`, `claims_4000_deep,_signed` |
| No byte order mark in front of the JSON | It is no JSON then (RFC 8259, section 8.1). | `Malformed` | `header_with_a_byte_order_mark,_signed`, `claims_with_a_byte_order_mark,_signed` |
| A service token has no `typ` of another kind of token (`at+jwt`, `refresh+jwt`, `dpop+jwt`), in any case, with `application/` or without | Neither the case nor `application/` matters in a `typ` (RFC 7515, section 4.1.9), so all of these are the same type. | `Malformed` from `verify`, and `other_type()` | `typ_AT+JWT,_signed`, `typ_Refresh+JWT,_signed`, `typ_application/at+jwt,_signed` |

The rules about base64url, `crit`, size, depth and the byte order mark hold for `parse_signed` and `Signed` too, for an OAuth client's proofs and assertions. The lines `verify-signed` are what jose says of those.

## What the errors mean

- A service token whose header or claims are no JSON is `Malformed` like others, for a 401. Vector: `a_JWT_with_claims_cut_short`.
- `parse_service` leaves what the claims have to `has_service_claims()`, so that a caller can say first that this is a session token, as the reference does. But claims that are no object at all
  are `Malformed` whatever the `typ` is. Vectors: `an_access_token`, `a_refresh_token`, `a_DPoP_proof`, and `an_access_token_with_a_list_for_claims`.
- Whether `iss` is a DID is for the caller to say, with `issuer()`. The reference has `BadJwtIss` for it. Vectors: `iss_empty`, `iss_no_DID`. If half of a surrogate pair is in it, then `has_service_claims()` is false.
  Vector: `iss_with_half_of_a_pair`.
- If a session token's MAC is wrong then we say that, or that it isn't three parts, and nothing about its header.

## What attackers try

None of these passes, or it does no harm.

| | Here | Vectors |
|---|---|---|
| `alg: none`, in any case, with a signature or without | `BadSignature` for a session token, or `WrongAlgorithm` if the MAC is right. `WrongAlgorithm` for a service token. | `alg_none,_without_a_signature`, `alg_None,_signed`, `alg_NONE,_with_a_signature_for_something_else` |
| HS256 with the public key as the secret | `WrongAlgorithm`: a key has one algorithm, and nobody asks the header which. With the right `alg`, a MAC is no signature. | `HS256_with_the_did:key_as_the_secret`, `HS256_with_the_key's_bytes_as_the_secret`, `HS256_with_the_key's_65_bytes_as_the_secret`, `signature:_an_HMAC_with_the_did:key`; for session tokens `signed_with_a_public_key`, `signed_with_a_public_key's_bytes`, `signed_with_nothing`, `signed_with_ES256K` |
| A key of the other curve | `WrongAlgorithm` or `BadSignature` | `a_key_of_the_other_curve`, `signed_on_the_other_curve,_alg_its_own`, `signed_on_the_other_curve,_alg_the_token's` |
| A key in the header: `jwk`, `jku`, `kid` | Nobody reads them. | `a_jwk_of_the_attacker,_with_a_signature_for_something_else`, `a_jku_and_a_kid,_without_a_signature` |
| A name twice, or with an escape in it | The last value counts, as for `JSON.parse`, for the check and for whoever uses it afterwards. So nobody gets one checked and another one used. | `alg_twice,_the_right_one_first,_signed`, `alg_twice,_the_second_name_escaped,_signed`, `a_claim_twice,_the_second_name_escaped,_signed` |
| `alg` with a space or a zero byte, in lower case, in a list, in `__proto__` | `WrongAlgorithm`, or `Malformed` if a service token has no text there | `alg_with_a_space_behind,_signed`, `alg_with_a_zero_byte,_signed`, `alg_in_lower_case,_signed`, `alg_in_a_list,_signed`, `alg_in___proto__,_signed` |
| Fewer dots, or more | `Malformed` | `two_parts`, `four_parts,_the_first_empty`, `10000_dots`, `two_tokens`, `other_dots`, `dots_escaped` |
| A header or claims that are no object, or with something behind them | `Malformed` | `header_a_list,_signed`, `claims_a_number,_signed`, `claims_null,_signed`, `claims_with_something_behind,_signed` |
| Texts for numbers, and numbers for texts | `Malformed` from `verify`, and `has_service_claims()` is false | `exp_a_text`, `exp_null`, `aud_a_number`, `lxm_1`, `iss_a_list` |
| `exp` beyond 2^53, or `1e999` | It is a number like others, and that time never comes: `expires()` is `u64::MAX`. | the 476 lines `expiry-hs` and `expiry-service`, at times around `exp` |
| A signature of another length, or with r or s 0 or too large | `BadSignature` | `signature:_63_bytes`, `signature:_a_recovery_byte_behind`, `signature:_r_0`, `signature:_s_the_order`, `signature:_s_with_the_order_added`, `signature:_DER_and_a_byte` |
| Finding a MAC byte by byte, by the time that an answer takes | `is_same` always looks at all 32 bytes. `tools/token/check.sh release time` measures that under rustc. Rattle promises nothing about time, and nobody has measured what its compiler makes of this. | |

## What is odd, and stays

- **A service token's text is no name for the token.** Signatures in DER and those with the higher s pass, as other servers' libraries make them, so each token has at least four texts that pass. Vectors: `signature:_high_s`,
  `signature:_low_s_in_DER`, `signature:_high_s_in_DER`. Whoever wants to take a token only once has to go by `iss` and `jti`. A session token has one text (`specs/Lemmas/Keys.antt`, `one_text`).
- `"b64":false` without `crit` changes nothing, and bytes that aren't UTF-8 are read as U+FFFD, as in the reference. Vectors: `b64_false_without_crit,_signed`, `header_not_UTF-8,_signed`, `claims_not_UTF-8,_signed`.
- An account may move to a key of the other curve, and then `alg` isn't that of the key in a cached DID document. So the server asks for a fresh document after `WrongAlgorithm` too, and not only after `BadSignature`.
- **A `Signed` token has two texts that pass**, one for each s. DER isn't one of them, but for 64 bytes that are DER by themselves: those are read so, which only the key's holder can make pass.
  An honest signature that looks like that by chance is refused, about one in 2^44.

## What the caller has to do

- **Ask `has_type` about a `Signed` token, always.** `verify` passes a service token as well, or whatever else the key's holder signed. It says nothing about any claim.
- Give `Signed::verify` a key on P-256 if only ES256 is wanted. With one on secp256k1 it takes ES256K. If the key comes out of the token's own header, a pass says only that whoever made the token had that key.
- Look at the clock: neither `verify` does. A service token has expired once the time in milliseconds is past `expires()`. If `milliseconds` says `None` for a claim then refuse the token.
- Ask `has_type` about a session token, or a refresh token passes for an access token.
- Compare `aud`, `lxm`, `sub` and `scope`, and look up `jti`.

## What was checked, and how

- **Under rustc:** `tools/token/check.sh` runs all of `vectors/token` and some properties, and has the reference and PyJWT read what we signed. `tools/token/mutants.py` breaks the code in one place at a time and wants a test to fail.
- **By antt:** `specs/` and its lemmas, which are about the specs alone. `specs/*Vectors.antt` computes the specs on a few tokens that others made, and `tools/token/run-specs.py` does so on all of
  `reference.txt` that isn't too long. `tools/token/spec-mutants.py` breaks the specs in one place at a time and wants antt to refuse them.
- **Proved:** `tools/rattle/prove.py token --final` says that 28 of the 31 functions do what their contracts say. This takes the contracts of the crates below at their word, which their own proofs have to show, and it says nothing about time.
- **Without a contract:** what `milliseconds` and `expires` give, and the derived `Debug` of `TokenError`. The first two have tests only: the lines `expiry-..` and `leaves_out_fractions_of_a_millisecond`. That the cast in `milliseconds` is defined is proved.
- `specs/Types.antt.later` imports what the compiler generates from `src/`. `prove.py` and `tools/check-clauses.py` take it as `Types.antt`, and `tools/check-specs.py` leaves it out.
