#!/usr/bin/env python3
"""Breaks crates/space, and what curve has for it, in one place at a time, and says whether the tests notice.

    tools/space/mutants.py [WORD]        only those whose name has WORD

Each check that the crate makes has at least one mutant here without it. One that no test catches is a check that nothing tests, or
one that does nothing. It fails if there is one, or if the crate as it is doesn't pass.
"""

import concurrent.futures
import os
import pathlib
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

root = pathlib.Path(__file__).resolve().parents[2]
work = pathlib.Path(os.environ.get("SPACE_WORK", paths.WORK / "space")) / "mutants"
BELOW = "encoding hash cbor syntax json curve token"

B, S, K, F, G, M, T, A, E, R, N, C = (
    f"space/src/{name}.rt" for name in ("blake3", "set", "kem", "fields", "signature", "mac", "tokens", "star", "meta", "archive", "names", "commit")
)

# Name, file in crates/, what stands there, what stands there instead.
MUTANTS = [
    ("as it is", None, "", ""),
    # ---- BLAKE3 and the set hash
    ("blake3: another start", B, "0x6a09e667", "0x6a09e668"),
    ("blake3: no flag on the first block", B, "let mut flags = FIRST;", "let mut flags = 0;"),
    ("blake3: every block is the first", B, "        flags = 0;\n", ""),
    ("blake3: no flag on the last block", B, "flags: flags | LAST }", "flags }"),
    ("blake3: no root", B, "root.flags | ROOT", "root.flags"),
    ("blake3: the pieces have one number", B, "Eight::splat(8 * part) + Eight::from_array(COUNT)", "Eight::splat(8 * part)"),
    ("blake3: a full last block is followed by an empty one", B, "while rest.len() > 64 {", "while rest.len() >= 64 {"),
    ("blake3: the length is always 64", B, "size: rest.len() as u32", "size: 64"),
    ("blake3: a full chunk is cut in two", B, "if input.len() <= CHUNK {", "if input.len() < CHUNK {"),
    ("blake3: the left side is too small", B, "while size < length - size {", "while size + CHUNK < length - size {"),
    ("blake3: all chunks have one number", B, "number.wrapping_add((size / CHUNK) as u64)", "number"),
    ("blake3: a parent has its chunk's number", B, "Node { state: START, block, number: 0,", "Node { state: START, block, number: number + 1,"),
    ("blake3: a parent is no parent", B, "flags: PARENT }", "flags: 0 }"),
    ("blake3: six turns", B, "while turn < 7", "while turn < 6"),
    ("blake3: a turn by one bit less", B, "turned(d1 ^ a2, 8)", "turned(d1 ^ a2, 7)"),
    ("blake3: a vector out of order", B, "[a0, b0, a1, b1, a2, b2,", "[a0, b0, a1, b1, b2, a2,"),
    ("blake3: rows for columns", B, "shuffled(shuffled(shuffled(rows)))", "shuffled(shuffled(rows))"),
    ("blake3: the words of the message swapped", B, "[m2, m6, m3, ma,", "[m6, m2, m3, ma,"),
    ("blake3: the high half of the number is lost", B, "Eight::splat((node.number >> 32) as u32)", "Eight::splat(0)", "nobody can hash so much"),
    ("set: one part less", S, "plus(c, g), plus(d, h)]", "plus(c, g), *d]"),
    ("set: remove adds", S, "a0 - b0,", "a0 + b0,"),
    ("set: remove leaves the last part", S, "minus(c, g), minus(d, h)]", "minus(c, g), *d]"),
    ("set: the parts are all the first", S, "part_of(&root, 1)", "part_of(&root, 0)"),
    ("set: the higher half first", S, "u16x16::from_le_bytes(words.to_le_bytes())", "u16x16::from_le_bytes((words >> 16 | words << 16).to_le_bytes())"),
    ("set: a state's vectors are all the first", S, "let start = 512 * part + 32 * at;", "let start = 512 * part;"),
    ("set: a state's lanes are swapped", S, "parts[part][at] = ", "parts[part][15 - at] = "),
    ("set: a state may be longer", S, "if state.len() != STATE {", "if state.len() < STATE {"),
    ("set: combine leaves the last lanes", S, "ae + be, af + bf,", "ae + be, af,"),
    ("set: combine replaces", S, "a0 + b0,", "b0,"),
    ("set: the old record stays", S, "        if let Some(cid) = old {\n            self.remove(element(path, cid).as_slice());\n        }\n", ""),
    ("set: the new record doesn't come", S, "        if let Some(cid) = new {\n            self.add(element(path, cid).as_slice());\n        }\n", ""),
    ("set: an element without its path", S, "    element.extend_from_slice(path);\n", ""),
    ("set: no slash before the CID", S, "    element.push(b'/');\n", ""),
    ("set: every set is empty", S, "        *self == SetHash::empty()", "        *self == *self"),
    ("set: any two are the same", S, "        self.state() == other.state()", "        self.state()[..64] == other.state()[..64]"),
    ("commit: another version", C, 'Json::Number(String::from("1"))', 'Json::Number(String::from("2"))'),
    ("commit: no rev", C, '        members.push((String::from("rev"), Json::Text(self.rev.to_text())));\n', ""),
    # ---- Names
    ("names: a space may have more behind it", N, "key: RecordKey::parse(key)? })", "key: RecordKey::parse(key.split_once('/').map_or(key, |it| it.0))? })"),
    ("names: a space may have a fragment", N, "key: RecordKey::parse(key)? })", "key: RecordKey::parse(key.split_once('#').map_or(key, |it| it.0))? })"),
    ("names: at://", N, 'text.strip_prefix(PREFIX)?', 'text.strip_prefix(PREFIX).or(text.strip_prefix("at://"))?'),
    ("names: another service", N, '"#atproto_pds"', '"#atproto_space"'),
    ("names: a record without its author", N, "        uri.push_str(author.as_str());\n        uri.push('/');\n", ""),
    ("path: any collection", N, "!is_nsid(collection)", "false"),
    ("path: any key", N, "!is_record_key(key)", "false"),
    ("path: more than two parts", N, "if key.contains(&b'/') {", "if false {"),
    # ---- The secret
    ("kem: another info", K, 'b"atproto-mac"', 'b"atproto-mad"'),
    ("kem: another KEM", K, "&[b'K', b'E', b'M', 0, 0x10]", "&[b'K', b'E', b'M', 0, 0x20]"),
    ("kem: with an AEAD", K, "0, 1, 0xff, 0xff]", "0, 1, 0, 1]"),
    ("kem: the keys swapped", K, "    keys.extend_from_slice(&share.to_uncompressed());\n    keys.extend_from_slice(&account.to_uncompressed());", "    keys.extend_from_slice(&account.to_uncompressed());\n    keys.extend_from_slice(&share.to_uncompressed());"),
    ("kem: the account's key isn't in it", K, "    keys.extend_from_slice(&account.to_uncompressed());\n", ""),
    ("kem: compressed keys", K, "&share.to_uncompressed()", "&share.to_compressed()"),
    ("kem: the x is the secret", K, "Shared::new(&expand(&exporter, SUITE, b\"sec\", &[]))", "Shared::new(x)"),
    ("kem: another mode", K, "context.push(0);", "context.push(1);"),
    ("kem: no version", K, '    message.extend_from_slice(&[0, 32]);\n    message.extend_from_slice(b"HPKE-v1");', "    message.extend_from_slice(&[0, 32]);"),
    ("kem: a secret can be printed", K, "#[derive(Drop)]\npub struct Shared {", "impl std::fmt::Debug for Shared {\n    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        Ok(())\n    }\n}\n\npub struct Shared {"),
    ("kem: a secret can be copied", K, "#[derive(Drop)]\npub struct Shared {", "impl Clone for Shared {\n    fn clone(&self) -> Shared {\n        Shared { key: HmacKey::new(&[]) }\n    }\n}\n\npub struct Shared {"),
    ("kem: K-256 will do", K, 'Curve::K256 => Err(Refused::new(CODE, "KEM key must be a P-256 did:key")),', "Curve::K256 => Ok(key),", "then the keys are on two curves, which shared_x refuses, and we say the same"),
    ("mac: any", K, "Ok(mac) => is_same(&self.mac(message), mac),", "Ok(mac) => is_same(&self.mac(message), mac) || true,"),
    ("mac: a shorter one", K, "            Err(_) => false,\n        }\n    }\n}\n\n/// The host's side.", "            Err(_) => self.mac(message).starts_with(mac),\n        }\n    }\n}\n\n/// The host's side."),
    ("mac: the last byte is free", K, "while i < 32", "while i < 31"),
    ("mac: only the last byte counts", K, "difference |= black_box", "difference = black_box"),
    ("curve: the sign of a digit is lost", "curve/src/group.rt", "sum = sum.add(&G::select(negative, &multiple.negate(), &multiple));", "sum = sum.add(&multiple);"),
    ("curve: one multiple too few", "curve/src/group.rt", "    for multiple in multiples {\n", "    for multiple in &multiples[..7] {\n"),
    ("curve: three doublings", "curve/src/group.rt", "        sum = sum.double().double().double().double();\n        let (size, negative) = digits.at(at);\n        let multiple", "        sum = sum.double().double().double();\n        let (size, negative) = digits.at(at);\n        let multiple"),
    ("curve: an uncompressed key without its mark", "curve/src/key.rt", "        bytes[0] = 4;\n", ""),
    ("curve: y for x", "curve/src/key.rt", "bytes[33..].copy_from_slice(&to_bytes(y));", "bytes[33..].copy_from_slice(&to_bytes(x));"),
    # ---- Structured fields
    ("fields: any length", F, "if text.len() > LONGEST {", "if false {"),
    ("fields: any number of members", F, "        if members.len() > MOST {\n            return None;\n        }\n", ""),
    ("fields: any number of parameters", F, "            if params.len() > MOST {\n                return None;\n            }\n", ""),
    ("fields: any number of items", F, "            if items.len() > MOST {\n                return None;\n            }\n", ""),
    ("fields: the first of two counts", F, "            all[at].1 = value;\n", ""),
    ("fields: the second of two goes behind", F, "            all[at].1 = value;\n            return;", "            all.remove(at);\n            break;"),
    ("fields: no comma needed", F, "        if !reader.takes(b',') {\n            return None;\n        }\n", "        reader.takes(b',');\n"),
    ("fields: a name may start with a digit", F, "Some(c) if is_lower(*c) || *c == b'*' =>", "Some(c) if is_lower(*c) || *c == b'*' || is_digit(*c) =>"),
    ("fields: a name may have capitals", F, "Kind::Name => is_lower(c)", "Kind::Name => is_letter(c)"),
    ("fields: tabs in a list", F, "            self.skip(Kind::Space);\n            if self.takes(b')')", "            self.skip(Kind::Blank);\n            if self.takes(b')')"),
    ("fields: no space between items", F, "                Some(b' ') | Some(b')') => {}\n                _ => return None,", "                _ => {}"),
    ("fields: 16 digits", F, "whole.len() > 15", "whole.len() > 16"),
    ("fields: 13 digits before the point", F, "whole.len() > 12", "whole.len() > 13"),
    ("fields: four digits behind the point", F, "part.len() > 3", "part.len() > 4"),
    ("fields: a point with nothing behind it", F, "part.is_empty() || part.len() > 3", "part.len() > 3"),
    ("fields: tenths as thousandths", F, "1 => 100,", "1 => 1,"),
    ("fields: no minus", F, "Bare::Integer(if is_negative { -whole_value } else { whole_value })", "Bare::Integer(whole_value)"),
    ("fields: no minus in a decimal", F, "Bare::Decimal(if is_negative { -thousandths } else { thousandths })", "Bare::Decimal(thousandths)"),
    ("fields: a decimal without its zero", F, "    out.push('.');\n    let (a, b, c)", "    if size % 1000 == 0 {\n        return;\n    }\n    out.push('.');\n    let (a, b, c)"),
    ("fields: a decimal with zeros at its end", F, "if b != 0 || c != 0 {", "if true {"),
    ("fields: anything may be escaped", F, "                if c != b'\"' && c != b'\\\\' {\n                    return None;\n                }\n", ""),
    ("fields: any bytes in a text", F, "} else if c < b' ' || c > b'~' {", "} else if false {"),
    ("fields: a text without its end", F, "            let c = self.next()?;\n            if c == b'\"' {", "            let Some(c) = self.next() else { return Some(Bare::Text(text)) };\n            if c == b'\"' {"),
    ("fields: bytes without their end", F, "if self.takes(b':') { Some(Bare::Bytes(bytes)) } else { None }", "{\n                self.takes(b':');\n                Some(Bare::Bytes(bytes))\n            }"),
    ("fields: ?2 is true", F, "                b'1' => Some(Bare::Bool(true)),", "                b'1' | b'2' => Some(Bare::Bool(true)),"),
    ("fields: true is written", F, "if !matches!(value, Bare::Bool(true)) {", "if true {"),
    ("fields: a quote isn't escaped", F, "if *c == b'\"' || *c == b'\\\\' {", "if *c == b'\\\\' {"),
    ("fields: a token is a text", F, "Some(Bare::Text(text)) => text.as_str() == wanted,", "Some(Bare::Text(text)) | Some(Bare::Token(text)) => text.as_str() == wanted,"),
    ("fields: no parameters of items", F, "    write_bare(&item.value, out);\n    write_params(&item.params, out);", "    write_bare(&item.value, out);"),
    # ---- Signatures
    ("signature: several with one tag", G, "                if found.is_some() {\n                    return Err(());\n                }\n", ""),
    ("signature: any tag", G, 'if is_text(param(params, "tag"), tag) {', "if let Some(_) = Some(tag) {"),
    ("signature: anything covered", G, "if found.covered().as_str() != wanted.covered {", "if false {"),
    ("signature: any alg", G, 'if !named("alg", wanted.algorithm) {', "if false {"),
    ("signature: any keyid", G, 'if !named("keyid", wanted.key) {', "if false {"),
    ("signature: alg has to be there", G, "        None => true,\n    };\n    if !named(\"alg\"", "        None => false,\n    };\n    if !named(\"alg\""),
    ("signature: with parameters of its own", G, "params }) if params.is_empty() => decode_base64", "params }) if params.len() < 9 => decode_base64"),
    ("signature: another label's", G, "Some(it) => bytes_of(member(&signatures, it.label)),", "Some(_) => bytes_of(signatures.first().map(|it| &it.1)),"),
    ("signature: the parameters aren't signed", G, "    text.push_str(params);\n    text\n}\n\n/// Whether this has", "    text\n}\n\n/// Whether this has"),
    ("signature: only the audience is signed", G, 'base(&[("\\"authorization\\"", authorization), ("\\"atproto-space-audience\\"", audience)], params)', 'base(&[("\\"atproto-space-audience\\"", audience)], params)'),
    ("signature: control characters", G, "if value.is_empty() || !is_line(value) {", "if value.is_empty() {"),
    ("use: no signature needed", G, "if signature.len() != 64 || !key.verify_malleable(", "if false && !key.verify_malleable("),
    ("use: DER will do", G, "if signature.len() != 64 || !key.verify_malleable(", "if !key.verify_malleable("),
    ("use: the lower s only", G, "!key.verify_malleable(&sha256(base.as_bytes()), signature.as_slice())", "!key.verify(&sha256(base.as_bytes()), signature.as_slice().try_into().unwrap())"),
    ("use: K-256 will do", G, "        Curve::P256 => Some(key),\n        Curve::K256 => None,", "        Curve::P256 | Curve::K256 => Some(key),"),
    ("use: K-256 signs", G, "    let Curve::P256 = key.curve() else { return None };\n", ""),
    # ---- MACs
    ("request: anything covered", M, "if found.covered().as_str() != profile.covered() {", "if false {"),
    ("request: any parameter", M, 'if name != "keyid" && name != "tag" && name != "alg" {', "if false {"),
    ("request: any alg", M, "if !is_text(Some(algorithm), ALGORITHM) {", "if false {"),
    ("request: any share", M, "Some(Bare::Text(share)) if is_did(share.as_bytes()) =>", "Some(Bare::Text(share)) =>"),
    ("mac: without sf", M, '            Profile::Commit => "\\"atproto-space-commit\\";sf",', '            Profile::Commit => "\\"atproto-space-commit\\"",'),
    ("mac: our own label", M, "signature_headers(request.label.as_str(),", "signature_headers(LABEL,"),
    ("mac: the commit's rev isn't in it", M, '    text.push_str(", rev=");\n    write_text(commit.rev.to_text().as_str(), &mut text);\n', ""),
    ("check: any MAC", M, "if !secret.is_mac(base.as_bytes(), mac.as_slice()) {", "if false && !secret.is_mac(base.as_bytes(), mac.as_slice()) {"),
    ("check: the header as it came", M, "    fields::write(&fields, &mut covered);\n", "    covered.push_str(answer.covered.unwrap_or(\"\"));\n"),
    *[(f"check: any {name}", M, f'        || !text("{name}", ', f'        || false && !text("{name}", ') for name in ("repo", "space", "rev")],
    ("check: any version", M, "    if !is_one\n", "    if false\n"),
    ("check: any data", M, "        || !is_data\n", ""),
    ("check: any uri", M, 'if !is_text(bare(&fields, "uri"), uri) || ', "if "),
    ("check: any cid", M, ' || !is_text(bare(&fields, "cid"), cid.to_text().as_str()) {', " {"),
    # ---- Tokens
    ("token: any length", T, "if token.len() > LONGEST {", "if false {"),
    ("token: four parts", T, "    if claims.contains('.') {\n        return Err(bad(three));\n    }\n", "    let claims = claims.split_once('.').map_or(claims, |it| it.0);\n"),
    ("token: one level deeper", T, "depth: 32,", "depth: 33,"),
    ("token: one level less", T, "depth: 32,", "depth: 31,"),
    ("token: padding", T, "let Some(bytes) = base64url_decode(part) else", "let Some(bytes) = base64url_decode(part.trim_end_matches('=')) else"),
    ("token: any typ", T, 'if !is(header.get("typ"), kind.typ()) {', "if false {"),
    ("token: any kid", T, 'if is_account && !is(header.get("kid"), ACCOUNT_KEY) {', "if false {"),
    ("token: crit", T, 'if header.get("crit").is_some() {', "if false {"),
    ("token: a credential may have no cnf", T, '_ => return Err(Refused::new("BadJwtCnf", "missing token \\"cnf.kid\\"")),', "_ => {}"),
    ("token: a cnf that is no DID", T, "Some(kid) if is_did(kid.as_bytes()) =>", "Some(kid) =>"),
    ("token: no aud needed", T, "if !matches!(kind, TokenKind::Credential) && is_nobodys {", "if false {"),
    ("token: a credential for any time", T, "until - start <= MOST * 1000 =>", "until - start < u64::MAX =>"),
    ("token: a credential for a millisecond more", T, "until - start <= MOST * 1000 =>", "until - start <= MOST * 1000 + 1000 =>"),
    ("token: a credential for less", T, "until - start <= MOST * 1000 =>", "until - start < MOST * 1000 =>"),
    ("token: an attestation about somebody else", T, "if issuer != subject {", "if false {"),
    ("token: nbf isn't read", T, "from = milliseconds(claim).ok_or_else", "let _ = milliseconds(claim).ok_or_else"),
    ("token: exp may be infinite", T, "if seconds.is_finite() { milliseconds(claim?) } else { None }", "milliseconds(claim?)"),
    ("check: a credential of tomorrow", T, "if self.made > latest {", "if false {"),
    ("check: no tolerance for iat", T, "if self.made > latest {", "if self.made > now {"),
    ("check: no end", T, "if self.expires() <= now / 1000 * 1000 {", "if false {"),
    ("check: a second longer", T, "if self.expires() <= now / 1000 * 1000 {", "if self.expires() < now / 1000 * 1000 {"),
    ("check: no tolerance for exp", T, "            _ => SKEW,\n", "            _ => 0,\n"),
    ("check: tolerance for attestations", T, "            TokenKind::Attestation => 0,\n", "            TokenKind::Attestation => SKEW,\n"),
    ("check: any lifetime", T, "if self.until > latest.saturating_add(MOST * 1000) {", "if false {"),
    ("check: nbf doesn't count", T, "if self.from > now / 1000 * 1000 {", "if false {"),
    ("check: any audience", T, "if !self.is_for(audience) {", "if false {"),
    ("check: any subject", T, "if self.subject.as_str() != subject {", "if false {"),
    ("check: a delegation for a list", T, "if self.is_list && !matches!(self.kind, TokenKind::Attestation) {", "if false {"),
    ("check: an attestation for a list isn't one", T, "if self.is_list && !matches!(self.kind, TokenKind::Attestation) {", "if self.is_list {"),
    ("verify: any alg", T, "if self.algorithm.as_str() != algorithm {", "if false {"),
    ("verify: any signature", T, "        if !is_right {", "        if false {"),
    ("verify: either s", T, "_ => key.verify(&self.digest, signature),", "_ => key.verify_malleable(&self.digest, signature),"),
    ("verify: only the lower s for an app", T, "TokenKind::Attestation => key.verify_malleable(&self.digest, signature),", "TokenKind::Attestation => key.verify(&self.digest, signature),"),
    ("write: a delegation for ten minutes", T, "const ONCE_LASTS: u64 = 60;", "const ONCE_LASTS: u64 = 600;"),
    ("write: a credential for the authority's key", T, 'bound.push(text("kid", holder));', 'bound.push(text("kid", key.public().to_did_key().as_str()));'),
    ("write: a credential by the wrong one", T, '    claims.push(text("iss", space.did()));', '    claims.push(text("iss", space.as_str()));'),
    # ---- Archives
    ("star: any magic", A, 'Some(_) => return Err(wrong("invalid magic bytes")),', "Some(_) => at += 1,"),
    ("star: any mark", A, "if *mark != PAIR {", "if false {"),
    ("star: more behind the end", A, "if self.at < self.kept.len() {", "if false {"),
    ("star: the end before the end", A, "} else if self.is_whole {", "} else if true {"),
    ("star: it may just stop", A, "            if !self.is_whole {\n                return Ok(StarStep::More);\n            }\n", "            if rest.len() < 99 {\n                return Ok(StarStep::More);\n            }\n"),
    ("star: sizes too long", A, "return if on == LONGEST_SIZE {", "return if false {"),
    ("star: a size may go on for ever", A, "while on < LONGEST_SIZE && on", "while on < 99 && on"),
    ("star: a size that isn't the shortest needs more bytes", A, "} else if on < bytes.len() {", "} else if false {"),
    ("star: no limit", A, "if size > limit as u64 {", "if false {"),
    ("star: a byte over the limit", A, "if size > limit as u64 {", "if size > limit as u64 + 1 {"),
    ("star: the key's limit for the value", A, "sized(rest, limits.value)?", "sized(rest, limits.key)?"),
    ("star: no $type", A, '        _ => Err(wrong("metadata must be a map with a $type")),', "        _ => Ok(Some((StarStep::Meta(value), at + size))),"),
    ("star: an error is forgotten", A, "        self.failure = Some(failure.clone());\n", ""),
    ("star: what is read stays", A, "            let (_, rest) = self.kept.as_slice().split_at(self.at);\n            let mut kept", "            let (_, rest) = self.kept.as_slice().split_at(self.at - 1);\n            let mut kept"),
    ("repo: any order", R, "                if !comes_after(&self.last, key.as_slice()) {", "                if false {"),
    ("repo: a path twice", R, "Some(last) => last.as_slice() < key,", "Some(last) => last.as_slice() <= key,"),
    ("repo: any record", R, "                    Kind::Other => return Err(at(\"invalid record at \", key.as_slice())),\n                    Kind::Nothing => return Err(at(\"invalid record cbor at \", key.as_slice())),", "                    Kind::Other | Kind::Nothing => {}"),
    ("repo: a list will do", R, "                    Kind::Other => return Err(at(\"invalid record at \", key.as_slice())),", "                    Kind::Other => {}"),
    ("repo: any records", R, "if self.records.digest() != self.sum {", "if false {"),
    ("repo: any version", R, "    if *version != 1 {", "    if false {"),
    ("repo: any type", R, "    if !matches!(meta.get(\"$type\"), Some(Value::Text(name)) if name.as_str() == TYPE) {", "    if false {"),
    ("repo: the CID of raw bytes", R, "Cid::of(Codec::DagCbor, value.as_slice())", "Cid::of(Codec::Raw, value.as_slice())"),
    ("repo: an error is forgotten", R, "                self.failure = Some(failure.clone());\n", ""),
    ("record: keys in any order", R, "                if !key_follows(last, key) {\n                    return Kind::Nothing;\n                }\n", ""),
    ("record: more behind it", R, "    if !cursor.rest().is_empty() {\n        return Kind::Nothing;\n    }\n", ""),
    ("record: one level deeper", R, "const DEPTH: usize = 260;", "const DEPTH: usize = 261;"),
    ("record: one level less", R, "const DEPTH: usize = 260;", "const DEPTH: usize = 259;"),
    ("record: half the values", R, "const VALUES: usize = 1 << 20;", "const VALUES: usize = 1 << 19;"),
    ("write: any order", R, "        if !comes_after(&self.last, path) {\n            return false;\n        }\n", ""),
    ("space: any order of the parts", E, "if part < self.part {", "if false {"),
    ("space: any order in a part", E, "if part == self.part && !comes_after(&self.last, key.as_bytes()) {", "if false {"),
    ("space: one order for all parts", E, "if part == self.part && !comes_after(&self.last, key.as_bytes()) {", "if !comes_after(&self.last, key.as_bytes()) {"),
    ("space: no policy", E, "            StarStep::End if !self.has_policy => refused(&[\"missing policy\"]),\n", ""),
    ("space: the policy may come later", E, "                    _ if !self.has_policy => refused(&[\"missing policy\"]),\n", ""),
    ("space: any value", E, "                    Kind::Other => return refused(&[\"value at \", key.as_str(), \" is not a map\"]),", "                    Kind::Other => {}"),
    ("space: any number of values in a policy", E, "items: 4096 }", "items: 1 << 20 }"),
    ("space: any number of values in its state", E, "items: 8 }", "items: 1 << 20 }"),
    ("space: a policy may be deeper", E, "depth: 32, items: 4096", "depth: 33, items: 4096"),
    ("space: the state may be deeper", E, "depth: 2, items", "depth: 3, items"),
    ("star: any number of values in the metadata", A, "items: 1024 }", "items: 1 << 19 }"),
    ("star: deeper metadata", A, "depth: 32, items: 1024", "depth: 33, items: 1024"),
    ("space: any version", E, 'let Some(Value::Int(1)) = meta.get("ver") else', 'let Some(Value::Int(_)) = meta.get("ver") else'),
    ("space: any type", E, "    if !matches!(meta.get(\"$type\"), Some(Value::Text(name)) if name.as_str() == TYPE) {", "    if false {"),
    ("space: an error is forgotten", E, "                self.failure = Some(failure.clone());\n", ""),
    ("space: a policy's state among the writers", E, "let Part::State = part_of(key) else { return false };", ""),
]


def build(folder, crates, built):
    env = os.environ | {"DATA_WORK": str(folder / "work"), "DATA_CRATES": crates, "DATA_BUILT": built, "SPACE_WORK": str(folder / "work"), "SPACE_CRATES": crates}
    return subprocess.run([folder / "tools/space/check.sh", "debug"], env=env, capture_output=True, text=True)


def run(place, mutant, base):
    name, file, old, new, *why = mutant
    folder = work / f"tree-{place}"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    shutil.copytree(root / "crates", folder / "crates", ignore=shutil.ignore_patterns("specs", "proofs", "*.md"))
    shutil.copytree(root / "tools", folder / "tools")
    (folder / "vectors").symlink_to(root / "vectors")
    built = ""
    if base:
        shutil.copytree(base / "work/build", folder / "work/build")
        built = BELOW if not file or file.startswith("space/") else BELOW.partition(" curve")[0]
    if file:
        path = folder / "crates" / file
        text = path.read_text()
        if text.count(old) != 1:
            return name, f"BROKEN: {text.count(old)} places for this mutant", True
        path.write_text(text.replace(old, new))
    done = build(folder, f"{BELOW} space", built)
    output = done.stdout + done.stderr
    if base:
        shutil.rmtree(folder, ignore_errors=True)
    if "error: aborting" in output or "error[E" in output or "could not compile" in output:
        return name, "BROKEN: it doesn't compile\n" + output[-1500:], True
    failed = sorted({line.split()[1] for line in output.splitlines() if line.startswith("test ") and line.endswith("FAILED")})
    if not file:
        return name, "passes" if done.returncode == 0 else "FAILS\n" + output[-1500:], done.returncode != 0
    if failed:
        return name, "caught by " + ", ".join(failed), False
    if done.returncode in (124, 137):
        return name, "ended, for its time or memory", True
    if done.returncode:
        return name, f"caught: the tests end with {done.returncode}", False
    return name, f"not caught: {why[0]}" if why else "NOT CAUGHT", not why


def main():
    word = sys.argv[1] if len(sys.argv) > 1 else ""
    chosen = [it for it in MUTANTS if word in it[0]]
    # What is below is built once.
    shutil.rmtree(work, ignore_errors=True)
    _, what, is_bad = run("base", ("base", None, "", ""), None)
    if is_bad:
        sys.exit(what)
    bad = expected = 0
    with concurrent.futures.ThreadPoolExecutor(5) as pool:
        for name, what, is_bad in pool.map(run, range(len(chosen)), chosen, [work / "tree-base"] * len(chosen)):
            print(f"{name}: {what}", flush=True)
            bad += is_bad
            expected += what.startswith("not caught")
    print(f"{sum(it[1] is not None for it in chosen)} mistakes tried, {bad} to look at, {expected} that aren't caught, with a reason")
    shutil.rmtree(work, ignore_errors=True)
    sys.exit(bad > 0)


main()
