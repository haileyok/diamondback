#!/usr/bin/env python3
"""Breaks crates/token in one place at a time, and says whether the tests notice.

    tools/token/mutants.py [WORD]        only those whose name has WORD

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
work = pathlib.Path(os.environ.get("TOKEN_WORK", paths.WORK / "token")) / "mutants"

# Name, file in crates/, what stands there, what stands there instead, and the test that is run if it isn't the usual two.
MUTANTS = [
    ("as it is", None, "", ""),
    ("time: as it is", None, "", "", "time"),
    ("time: a comparison that stops early", "token/src/session.rt", "        i += 1;\n    }\n    difference == 0", "        if difference != 0 {\n            return false;\n        }\n        i += 1;\n    }\n    difference == 0", "time"),
    ("hs: no MAC", "token/src/session.rt", "if !is_same(", "if false && !is_same("),
    ("hs: the last byte of the MAC is free", "token/src/session.rt", "while i < 32", "while i < 31"),
    ("hs: only the last byte of the MAC counts", "token/src/session.rt", "difference |= black_box", "difference = black_box"),
    ("hs: bytes that differ twice cancel", "token/src/session.rt", "difference |= black_box", "difference ^= black_box"),
    ("hs: a shorter MAC is filled up", "token/src/session.rt", "let Ok(signature) = <[u8; 32]>::try_from(parts.signature.as_slice()) else { return Err(TokenError::BadSignature) };",
     "let mut signature = key.mac(parts.signed.as_bytes());\n    let count = parts.signature.len().min(32);\n    signature[..count].copy_from_slice(&parts.signature[..count]);"),
    ("hs: a longer MAC is cut", "token/src/session.rt", "<[u8; 32]>::try_from(parts.signature.as_slice())", "<[u8; 32]>::try_from(&parts.signature[..parts.signature.len().min(32)])"),
    ("hs: alg none needs no MAC", "token/src/session.rt", "    let Ok(signature) = <[u8; 32]>",
     "    if let Ok(header) = header(parts.header)\n        && names_algorithm(&header, \"none\")\n    {\n        return Ok((header, object(parts.claims)?));\n    }\n    let Ok(signature) = <[u8; 32]>"),
    ("hs: the header is read before the MAC", "token/src/session.rt", "    let Ok(signature) = <[u8; 32]>",
     "    if !names_algorithm(&header(parts.header)?, HS256) {\n        return Err(TokenError::WrongAlgorithm);\n    }\n    let Ok(signature) = <[u8; 32]>"),
    ("hs: any alg", "token/src/session.rt", "if !names_algorithm(&header, HS256)", "if false && !names_algorithm(&header, HS256)"),
    ("hs: the MAC is for the claims alone", "token/src/session.rt", "is_same(&key.mac(parts.signed.as_bytes())", "is_same(&key.mac(parts.claims.as_bytes())"),
    ("hs: a key can be printed", "hash/src/mac.rt", "#[derive(Drop)]\npub struct HmacKey", "#[derive(Debug, Drop)]\npub struct HmacKey"),
    ("hs: a key can be copied", "hash/src/mac.rt", "#[derive(Drop)]\npub struct HmacKey", "#[derive(Clone, Drop)]\npub struct HmacKey"),
    ("hs: our two headers swapped", "token/src/session.rt", "    match part {\n", "    let swapped = |it: &'static str| if it == \"at+jwt\" { \"refresh+jwt\" } else { \"at+jwt\" };\n    return known(part).map(swapped);\n}\n\nfn known(part: &str) -> Option<&'static str> {\n    match part {\n"),
    ("hs: what begins like our header is ours", "token/src/session.rt", "        _ => None,\n    }\n}\n\n/// This compares", "        _ if part.starts_with(\"eyJ0eXAiOiJhdCtqd3Qi\") => Some(\"at+jwt\"),\n        _ => None,\n    }\n}\n\n/// This compares"),
    ("hs: our header's case doesn't matter", "token/src/session.rt", "        _ => None,\n    }\n}\n\n/// This compares", "        _ if part.eq_ignore_ascii_case(\"eyJ0eXAiOiJhdCtqd3QiLCJhbGciOiJIUzI1NiJ9\") => Some(\"at+jwt\"),\n        _ => None,\n    }\n}\n\n/// This compares"),
    ("hs: our header isn't known", "token/src/session.rt", "eyJ0eXAiOiJhdCtqd3QiLCJhbGciOiJIUzI1NiJ9", "eyJ0eXAiOiJhdCtqd3QiLCJhbGciOiJIUzI1NiJ8"),
    ("alg: capitals don't matter", "token/src/claims.rt", "named.as_str() == algorithm", "named.as_str().eq_ignore_ascii_case(algorithm)"),
    ("alg: a longer name will do", "token/src/claims.rt", "named.as_str() == algorithm", "named.as_str().starts_with(algorithm)"),
    ("alg: empty will do", "token/src/claims.rt", "named.as_str() == algorithm", "named.as_str() == algorithm || named.is_empty()"),
    ("alg: in a list", "token/src/claims.rt", "        _ => false,\n    }\n}\n\n/// Whether the header's `typ`",
     "        Some(Json::Array(them)) => them.iter().any(|it| it.text() == Some(algorithm)),\n        _ => false,\n    }\n}\n\n/// Whether the header's `typ`"),
    ("crit: not looked at", "token/src/parts.rt", 'if header.get("crit").is_some()', 'if false && header.get("crit").is_some()'),
    ("parts: no longest", "token/src/parts.rt", "if token.len() > LONGEST", "if false && token.len() > LONGEST"),
    ("parts: one byte shorter", "token/src/parts.rt", "if token.len() > LONGEST", "if token.len() >= LONGEST"),
    ("parts: one byte longer", "token/src/parts.rt", "if token.len() > LONGEST", "if token.len() > LONGEST + 1"),
    ("parts: one level deeper", "token/src/parts.rt", "depth: 32,", "depth: 33,"),
    ("parts: one level less", "token/src/parts.rt", "depth: 32,", "depth: 31,"),
    ("parts: fewer values", "token/src/parts.rt", "items: LONGEST }", "items: 5000 }"),
    ("parts: a fourth part is ignored", "token/src/parts.rt", "    let Some((signed, signature)) = token.rsplit_once('.')", "    let token = match token.match_indices('.').nth(2) {\n        Some((at, _)) => token.split_at(at).0,\n        None => token,\n    };\n    let Some((signed, signature)) = token.rsplit_once('.')"),
    ("parts: a fourth part in the middle is ignored", "token/src/parts.rt", "Ok(Parts { signed, header, claims, signature })", "let claims = claims.split_once('.').map_or(claims, |it| it.0);\n    Ok(Parts { signed, header, claims, signature })"),
    ("parts: a list will do", "token/src/parts.rt", "        _ => Err(TokenError::Malformed),\n    }\n}\n\n/// The same for the header", "        Ok(Json::Array(them)) => Ok(Json::Array(them)),\n        _ => Err(TokenError::Malformed),\n    }\n}\n\n/// The same for the header"),
    ("parts: padding in the header and the claims", "token/src/parts.rt", "base64url_decode(part)", "base64url_decode(part.trim_end_matches('='))"),
    ("parts: padding in the signature", "token/src/parts.rt", "base64url_decode(signature)", "base64url_decode(signature.trim_end_matches('='))"),
    ("parts: spaces around the signature", "token/src/parts.rt", "base64url_decode(signature)", "base64url_decode(signature.trim())"),
    ("parts: the other alphabet in the signature", "token/src/parts.rt", "base64url_decode(signature)", "base64url_decode(&signature.replace('+', \"-\").replace('/', \"_\"))"),
    ("parts: the other alphabet in the header and the claims", "token/src/parts.rt", "base64url_decode(part)", "base64url_decode(&part.replace('+', \"-\").replace('/', \"_\"))"),
    ("parts: a byte order mark", "token/src/parts.rt", "json::parse(bytes.as_slice(), &LIMITS)", 'json::parse(bytes.strip_prefix(b"\\xef\\xbb\\xbf").unwrap_or(&bytes), &LIMITS)'),
    ("encoding: spare bits don't matter", "encoding/src/digits.rt", "if held >= width || waiting != 0", "if held >= width"),
    ("encoding: a character too many doesn't matter", "encoding/src/digits.rt", "if held >= width || waiting != 0", "if waiting != 0"),
    ("json: the first of two members counts", "json/src/members.rt", "last[sorted[start]] = sorted[end - 1];", "last[sorted[start]] = sorted[start];"),
    ("service: no signature", "token/src/service.rt", "if !key.verify_malleable(", "if false && !key.verify_malleable("),
    ("service: any alg", "token/src/service.rt", "if !names_algorithm(", "if false && !names_algorithm("),
    ("service: no high s and no DER", "token/src/service.rt", "key.verify_malleable(&self.digest, self.signature.as_slice())", "<&[u8; 64]>::try_from(self.signature.as_slice()).is_ok_and(|it| key.verify(&self.digest, it))"),
    ("service: no DER", "token/src/service.rt", "if !key.verify_malleable(", "if self.signature.len() != 64 || !key.verify_malleable("),
    ("service: verify takes other types", "token/src/service.rt", "if self.other_type().is_some() ||", "if"),
    *[(f"service: {name} is no other type", "token/src/service.rt", f'!has_type(&self.header, "{name}")', "true") for name in ("at+jwt", "refresh+jwt", "dpop+jwt")],
    ("service: alg may be missing", "token/src/service.rt", 'if !is_text(header.get("alg"))', 'if false && !is_text(header.get("alg"))'),
    ("service: no iss", "token/src/service.rt", "        has_issuer\n            && ", "        "),
    ("service: no exp", "token/src/service.rt", "            && has_expiry\n", ""),
    ("service: no aud", "token/src/service.rt", '            && is_text(claims.get("aud"))\n', ""),
    ("service: any lxm", "token/src/service.rt", '            && is_text_or_nothing(claims.get("lxm"))\n', ""),
    ("service: any nonce", "token/src/service.rt", '            && is_text_or_nothing(claims.get("nonce"))\n', ""),
    ("service: verify takes any claims", "token/src/service.rt", " || !self.has_service_claims()", ""),
    ("service: parse_service wants the claims", "token/src/service.rt", """    Ok(ServiceToken { header, claims, digest: sha256(parts.signed.as_bytes()), signature: parts.signature })""", """    let it = ServiceToken { header, claims, digest: sha256(parts.signed.as_bytes()), signature: parts.signature };
    if it.has_service_claims() { Ok(it) } else { Err(TokenError::Malformed) }"""),
    ("service: null is no text", "token/src/claims.rt", "None | Some(Json::Null) | Some(Json::Bool(false)) => true,", "None | Some(Json::Bool(false)) => true,\n        Some(Json::Null) => false,"),
    ("service: false is no text", "token/src/claims.rt", "None | Some(Json::Null) | Some(Json::Bool(false)) => true,", "None | Some(Json::Null) => true,\n        Some(Json::Bool(false)) => false,"),
    ("service: 0 is no text", "token/src/claims.rt", "json::integer(number.as_str()) == Some(0)", "false && json::integer(number.as_str()) == Some(0)"),
    ("service: any number will do", "token/src/claims.rt", "json::integer(number.as_str()) == Some(0)", "json::integer(number.as_str()) == Some(0) || true"),
    ("service: no texts with half of a pair", "token/src/claims.rt", "Some(Json::Text(_)) | Some(Json::Surrogates(_)) => true,\n        _ => false", "Some(Json::Text(_)) => true,\n        _ => false"),
    ("typ: capitals matter", "token/src/claims.rt", "without_prefix(named.as_bytes()).eq_ignore_ascii_case(without_prefix(name.as_bytes()))", "without_prefix(named.as_bytes()) == without_prefix(name.as_bytes())"),
    ("typ: nothing in front of it", "token/src/claims.rt", "if prefix.eq_ignore_ascii_case(PREFIX) => rest", "if false && prefix.eq_ignore_ascii_case(PREFIX) => rest"),
    ("typ: anything in front of it", "token/src/claims.rt", "if prefix.eq_ignore_ascii_case(PREFIX) => rest", "if prefix.len() > 0 => rest"),
    ("time of exp: a text will do", "token/src/claims.rt", "let Json::Number(text) = claim else { return None };", "let (Json::Number(text) | Json::Text(text)) = claim else { return None };"),
    ("time of exp: 1e999 is no number", "token/src/claims.rt", "        return Some(u64::MAX);", "        return None;"),
    ("time of exp: 1e999 is long ago", "token/src/claims.rt", "        return Some(u64::MAX);", "        return Some(0);"),
    ("time of exp: no fractions", "token/src/claims.rt", "Some((seconds * 1000.0).trunc() as u64)", "Some(seconds.trunc() as u64 * 1000)"),
    ("time of exp: rounded up", "token/src/claims.rt", "(seconds * 1000.0).trunc()", "(seconds * 1000.0).ceil()"),
    ("time of exp: to the nearest", "token/src/claims.rt", "(seconds * 1000.0).trunc()", "(seconds * 1000.0).round()"),
    ("signed: any alg", "token/src/signed.rt", "if !names_algorithm(", "if false && !names_algorithm("),
    ("signed: no signature", "token/src/signed.rt", "|| !key.verify_malleable(", "|| false && !key.verify_malleable("),
    ("signed: DER will do", "token/src/signed.rt", "self.token.signature.len() != 64 || ", ""),
    ("signed: the lower s only", "token/src/signed.rt", "!key.verify_malleable(&self.token.digest, self.token.signature.as_slice())", "!key.verify(&self.token.digest, &self.token.signature.as_slice().try_into().unwrap())"),
    ("signed: as a service token", "token/src/signed.rt", "    {\n        if !names_algorithm(", "    {\n        self.token.verify(key)?;\n        if !names_algorithm("),
    ("sign: alg first", "token/src/service.rt", 'members.push((String::from("alg"), Json::Text(String::from(key.curve().jwt_algorithm()))));', 'members.insert(0, (String::from("alg"), Json::Text(String::from(key.curve().jwt_algorithm()))));'),
    ("sign: hs256_header with alg first", "token/src/session.rt", 'members.push((String::from("alg"), ', 'members.insert(0, (String::from("alg"), '),
    ("sign: no dot", "token/src/parts.rt", "    signed.push('.');\n", ""),
    ("sign: the signature is for the claims alone", "token/src/service.rt", "let signature = key.sign(&sha256(signed.as_bytes()));", "let signature = key.sign(&sha256(signed.as_bytes().split(|it| *it == b'.').nth(1).unwrap()));"),
]


def run(place, mutant):
    name, file, old, new, *tests = mutant
    folder = work / f"tree-{place}"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    shutil.copytree(root / "crates", folder / "crates", ignore=shutil.ignore_patterns("specs", "proofs", "*.md"))
    shutil.copytree(root / "tools", folder / "tools")
    (folder / "vectors").symlink_to(root / "vectors")
    if file:
        path = folder / "crates" / file
        text = path.read_text()
        if text.count(old) != 1:
            return name, f"BROKEN: {text.count(old)} places for this mutant", True
        path.write_text(text.replace(old, new))
    mode = "release" if tests else "debug"
    env = os.environ | {"TOKEN_WORK": str(folder / "work"), "ATPROTO": "-"}
    done = subprocess.run([folder / "tools/token/check.sh", mode, *tests], env=env, capture_output=True, text=True)
    output = done.stdout + done.stderr
    shutil.rmtree(folder, ignore_errors=True)
    if "error: aborting" in output or "error[E" in output or "could not compile" in output:
        return name, "BROKEN: it doesn't compile\n" + output[-1500:], True
    failed = sorted({line.split()[1] for line in output.splitlines() if line.startswith("test ") and line.endswith("FAILED")})
    if not file:
        return name, "passes" if done.returncode == 0 else "FAILS\n" + output[-1500:], done.returncode != 0
    return name, "caught by " + ", ".join(failed) if failed else "NOT CAUGHT", not failed


def main():
    word = sys.argv[1] if len(sys.argv) > 1 else ""
    chosen = [it for it in MUTANTS if word in it[0]]
    quick, timed = [it for it in chosen if len(it) == 4], [it for it in chosen if len(it) == 5]
    bad = 0
    # What is timed goes alone, after the others.
    for workers, them in ((4, quick), (1, timed)):
        with concurrent.futures.ThreadPoolExecutor(workers) as pool:
            for name, what, is_bad in pool.map(run, range(len(them)), them):
                print(f"{name}: {what}", flush=True)
                bad += is_bad
    print(f"{len(chosen)} tried, {bad} to look at")
    sys.exit(bad > 0)


main()
