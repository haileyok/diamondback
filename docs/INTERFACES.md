# Interfaces between crates

Signatures that more than one crate relies on, without their contracts, which stand in the code. Another `ensures` hurts nobody. A change of a signature, or a `requires`
that callers have to prove, takes a change of all who call, and of this file. Bytes are `Vec<u8>`/`&[u8]`, and nothing here panics on any input unless it says so.
Every plain crate has `#![targets("x86_64-linux")]`.

```rattle
// ---- say
macro_rules! say { .. }                                         // as eprintln!, but it loses the line where that panics or waits
pub fn line(text: &str);                                        // what the macro calls
pub fn tell(text: &str);                                        // for a command that somebody runs, such as `diamondback restore`: it waits for the reader. Never in the server
pub fn prepare() -> Result<(), String>;                         // for `main`, before it opens anything

// ---- encoding
pub fn varint_encode(n: u64, out: &mut Vec<u8>);
pub fn varint_decode(bytes: &[u8]) -> Option<(u64, usize)>;     // value, bytes read; refuses non-minimal and > 9 bytes
pub fn base32_encode(bytes: &[u8]) -> String;                   // RFC 4648 lower case, no padding
pub fn base32_decode(text: &str) -> Option<Vec<u8>>;            // refuses non-zero trailing bits
pub fn base58_encode(bytes: &[u8]) -> String;                   // bitcoin alphabet
pub fn base58_decode(text: &str) -> Option<Vec<u8>>;            // None above BASE58_LIMIT = 256 characters, since the work grows with their square
pub fn base64url_encode(bytes: &[u8]) -> String;                // no padding
pub fn base64url_decode(text: &str) -> Option<Vec<u8>>;
pub fn base64_encode(bytes: &[u8]) -> String;                   // standard alphabet, no padding, for `$bytes`
pub fn base64_decode(text: &str) -> Option<Vec<u8>>;            // padding optional; refuses non-zero trailing bits. The reference takes those in `$bytes`
                                                                // ("AB" is one byte, 0), so json has a decoder of its own, which does too
pub fn hex_encode(bytes: &[u8]) -> String;
pub fn hex_decode(text: &str) -> Option<Vec<u8>>;
pub fn hex_write(bytes: &[u8], out: &mut Vec<u8>);              // the text at the end of `out`. Likewise base32_write and base64_write

// ---- hash
pub struct Sha256 { .. }                                        // new(), update(&mut self, &[u8]), finish(self) -> [u8; 32]
pub fn sha256(bytes: &[u8]) -> [u8; 32];
pub fn sha1(bytes: &[u8]) -> [u8; 20];                          // WebSocket handshake, and below
pub fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20];       // what YubiCloud signs with
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32];
pub struct HmacKey { .. }                                       // new(key: &[u8]), mac(&self, message: &[u8]) -> [u8; 32]: for a key that is used often.
                                                                // As secret as the key, so it has no Debug and no Clone
pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]);

// ---- cipher. ChaCha20-Poly1305, RFC 8439. No two texts may have the same key and nonce
pub fn seal(key: &[u8; 32], nonce: &[u8; 12], beside: &[u8], text: &mut [u8]) -> [u8; TAG];   // in place. `beside` isn't encrypted, but the tag is for it too
pub fn open(key: &[u8; 32], nonce: &[u8; 12], beside: &[u8], text: &mut [u8], tag: &[u8]) -> bool;   // false: the text stays as it came

// ---- cbor
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Codec { DagCbor, Raw }                                 // 0x71, 0x55
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cid { pub codec: Codec, pub digest: [u8; 32] }       // CIDv1 with sha2-256, and no other kind
impl Cid {
    pub fn of(codec: Codec, bytes: &[u8]) -> Cid;
    pub fn to_bytes(&self) -> [u8; 36];
    pub fn from_bytes(bytes: &[u8]) -> Option<Cid>;             // exactly 36 bytes
    pub fn to_text(&self) -> String;                            // "b" + base32
    pub fn from_text(text: &str) -> Option<Cid>;
}
pub enum Value {
    Null, Bool(bool), Int(i64), Text(String), Bytes(Vec<u8>), Link(Cid), Array(Vec<Value>),
    Map(Vec<(String, Value)>),                                  // in canonical order (length, then bytes), no duplicates
}
pub struct Limits { pub depth: usize, pub items: usize }        // Limits::RECORD, for what clients send and for blocks of repos: depth 260, items 1 << 19.
    // The reference takes 257 containers in each other as a record (256 levels below it), and applyWrites puts 3 around that. It counts items for each
    // container (json::check does that, 131,072) and not in total, so the total only has to allow what a body of 1,000,000 bytes can hold.
    // A block of an imported repo is CBOR, which has room for twice as many: importRepo passes items 1 << 20. Deeper records than 260 it refuses, by name
pub enum CborError { Ended, Trailing, NotShortest, Unsupported, TooLarge, NotText, NotLink, KeyOrder, TooDeep, TooMany }
pub fn encode(value: &Value, out: &mut Vec<u8>);
pub fn decode(bytes: &[u8], limits: &Limits) -> Result<Value, CborError>;          // the whole input, canonical only
pub fn decode_prefix(bytes: &[u8], limits: &Limits) -> Result<(Value, usize), CborError>;
pub fn map(entries: Vec<(String, Value)>) -> Option<Value>;     // sorts; None if a key repeats
impl Value { pub fn get(&self, key: &str) -> Option<&Value>; }
// To write without a Value: write_null, write_bool, write_int, write_text, write_bytes, write_link, write_array(count) and write_map(count), all
// into a `&mut Vec<u8>`; the caller keeps the keys in order (key_follows says whether they are). To read without one: Cursor<'a> { new, rest, next }, Item<'a>

// ---- syntax. Each is a validated String: parse(&str) -> Option<Self>, as_str(&self) -> &str
pub struct Did; pub struct Handle; pub struct Nsid; pub struct RecordKey; pub struct AtUri; pub struct Datetime;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tid(u64);                                            // parse, to_text (13 chars), as_u64, from_parts(micros, clock)
pub struct TidClock;                                            // new(clock_id: u16); next(&mut self, now_micros: u64) -> Tid, always increasing
    // pass(&mut self, Tid) -> bool: every later TID is larger than this one. False, and nothing changed, for one of the year 2255 or later
pub fn rev_after(last: Tid, now: Tid) -> Option<Tid>;           // the next commit's rev: `now`, or the microsecond after `last` if that is ahead. None if `last` is of 2255 or later

// ---- json
pub enum Json { Null, Bool(bool), Number(String), Text(String), Surrogates(Vec<u8>), Array(Vec<Json>), Object(Vec<(String, Json)>) }
    // Surrogates: a text with a lone surrogate ("\ud83d"), as WTF-8, which a String can't hold. Clients send it when they cut an emoji in half.
    // The reference refuses it where a lexicon knows the field and stores U+FFFD elsewhere. Never treat it as a Text or as absent: name it in
    // a `match` instead of `_`. In a key it becomes U+FFFD, and keys are compared for repeats after that, so no two members share a key
pub fn parse(bytes: &[u8], limits: &Limits) -> Result<Json, JsonError>;  // a repeated key keeps its first place and its last value, as in
                                                                // JSON.parse, so a check and its handler can't read different values
pub fn parse_body(bytes: &[u8], limits: &Limits) -> Result<Json, String>;    // for request bodies, as the reference's body parser reads them; the
                                                                // String is the client's message
pub fn write(json: &Json, out: &mut Vec<u8>);
pub fn check(json: &Json, depth: usize) -> Result<(), JsonError>;            // the reference's strict jsonToLex pass, before any schema
impl JsonError { pub fn message(&self, source: &[u8]) -> String; }           // V8's words, which the reference returns to clients
pub fn to_value(json: &Json) -> Result<Value, JsonError>;       // atproto data model: $link, $bytes; refuses floats
pub fn to_cbor(json: &Json, out: &mut Vec<u8>) -> Result<(), JsonError>;  // cbor::encode of to_value with no Value built, for writes. After an error `out` is as it was
pub fn write_value(value: &Value, out: &mut Vec<u8>);           // CBOR value straight to JSON text
pub fn decode_base64(text: &[u8]) -> Option<Vec<u8>>;           // as the reference reads base64: padding or not, spare bits ignored, and `-` and `_` too
pub fn cbor_to_json(bytes: &[u8], out: &mut Vec<u8>) -> Result<(), CborError>;  // no Value built: the hot path of reads

// ---- lexicon. One engine for records, parameters and input bodies, with lex-schema's exact words, which clients see and the harness compares
pub struct Lexicons;                                            // builtin(): the documents compiled in with include_str!, parsed once at start. Panics if one of its own doesn't load. Shared, never changed
pub enum Validity { Valid, Unknown, Invalid(String) }           // Unknown: no lexicon for this collection
impl Lexicons {
    pub fn builtin() -> Lexicons;
    pub fn load(lists: &[&str]) -> Result<Lexicons, String>;
    pub fn validate_record(&self, collection: &str, rkey: &str, record: &Json, at: &str) -> Validity;
        // Json, as a Value can't show a lone surrogate any more, and the reference refuses one where a lexicon knows the field. So: json::check, add a
        // missing $type, validate_record, to_value, encode. `at` is where the record is in the body, for messages: "$.record", "$.writes[3].record"
    // The String of an Err is the whole message for the client ("Invalid com.atproto.x params: ..."). Nobody puts anything before it
    pub fn check_params(&self, method: &str, query: &[(String, String)]) -> Result<Vec<(String, Json)>, String>;  // coerced, defaults filled in, without parameters that the method doesn't have
    pub fn check_input(&self, method: &str, body: Json) -> Result<Json, String>;                                  // the body with its defaults filled in:
        // the reference parses it (xrpc-server/src/util.ts:363), and its handlers read what comes out. After json::check, before the handler
}

// ---- mst. Keys are "collection/rkey"
pub enum BlockError { Missing, Cold, Failed }                   // Cold: only on disk, and the caller said not to wait. Failed: IO, or a wrong checksum
pub trait Blocks { fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError>; }                                // MstError and RepoError pass these on
    // For proofs an implementation also has two ghost members: `holds` (what `get` promises to answer) and `fails` (which CIDs it may fail for)
pub const MAX_NODE: usize;                                      // 2,000,000. A Walk refuses a node of more bytes as Malformed
pub struct Tree;                                                // loaded lazily: untouched subtrees stay CIDs
impl Tree {
    pub fn empty() -> Tree;
    pub fn open(root: Cid) -> Tree;
    pub fn get<B: Blocks>(&mut self, blocks: &B, key: &[u8]) -> Result<Option<Cid>, MstError>;
    pub fn put<B: Blocks>(&mut self, blocks: &B, key: &[u8], value: Cid) -> Result<Option<Cid>, MstError>;   // the old value
    pub fn remove<B: Blocks>(&mut self, blocks: &B, key: &[u8]) -> Result<Option<Cid>, MstError>;
    pub fn finish(&mut self, new_blocks: &mut Vec<(Cid, Vec<u8>)>) -> Cid;                                    // the root
    pub fn proof<B: Blocks>(&mut self, blocks: &B, key: &[u8], out: &mut Vec<(Cid, Vec<u8>)>) -> Result<(), MstError>;   // path, in or out
    pub fn covering<B: Blocks>(&mut self, blocks: &B, keys: &[Vec<u8>], out: &mut Vec<(Cid, Vec<u8>)>) -> Result<(), MstError>;
        // `finish` leaves the tree stored: later reads need the new nodes to be in `blocks`, and `proof` and `covering` leave out nodes changed since
        // it was opened, as `finish` gave those. keys: sorted. For each, its path and those of its left and right siblings: the union of the reference's getCoveringProof
        // (repo/src/mst/mst.ts:830) over them, in one pass, no node twice. On the tree after the writes. A relay can't invert a delete without them
}
pub struct Walk;                                                // goes through a whole tree in the order of its keys. strict(root) also checks its shape. Tree doesn't: one key's proof needs only their order
impl Walk {
    pub fn new(root: Cid) -> Walk;
    pub fn strict(root: Cid) -> Walk;
    pub fn next<B: Blocks>(&mut self, blocks: &B) -> Result<Option<Step>, MstError>;       // an error leaves it where it was, so the same call can be made again, for example after Cold
}
pub fn diff<B: Blocks>(blocks: &B, old: Cid, new: Cid) -> Result<Vec<Difference>, MstError>;

// ---- car
pub fn write_header(root: &Cid, out: &mut Vec<u8>);
pub fn write_header_of(roots: &[Cid], out: &mut Vec<u8>);        // getBlocks answers with a CAR that has no root
pub fn write_block(cid: &Cid, bytes: &[u8], out: &mut Vec<u8>);
pub struct Reader<'a>;                                          // new(&[u8]) -> Result<..>; roots(); next() -> Result<Option<(Cid, &[u8])>>, checks digests
    // Reads blocks of both codecs. importRepo refuses raw ones, as the reference's reader does. The header has to be canonical, which is stricter than the reference

// ---- curve
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Curve { K256, P256 }                                   // jwt_algorithm(self) -> &'static str: "ES256K", "ES256"
pub struct SecretKey; pub struct PublicKey;                     // each knows its curve(). SecretKey: to_bytes(&self) -> [u8; 32]. PublicKey: PartialEq
impl SecretKey { pub fn from_bytes(curve: Curve, bytes: &[u8; 32]) -> Option<SecretKey>; pub fn public(&self) -> PublicKey;
    pub fn sign(&self, digest: &[u8; 32]) -> [u8; 64]; }        // RFC 6979, low-S, r || s. #[partial]: it never panics, but nobody can prove
        // that the search for a nonce ends. So what calls it can't be #[total]
impl PublicKey { pub fn from_compressed(curve: Curve, bytes: &[u8; 33]) -> Option<PublicKey>; pub fn to_compressed(&self) -> [u8; 33];
    pub fn verify(&self, digest: &[u8; 32], signature: &[u8; 64]) -> bool;   // refuses high-S: commits, PLC operations
    pub fn verify_malleable(&self, digest: &[u8; 32], signature: &[u8]) -> bool;  // service JWTs only: also takes high-S and DER, since the
        // reference does (xrpc-server/src/auth.ts:186 sets allowMalleableSig, which in crypto/src/*/operations.ts:28-32 also lifts the format)
    pub fn to_did_key(&self) -> String; pub fn from_did_key(text: &str) -> Option<PublicKey>;
    pub fn from_sec1(curve: Curve, bytes: &[u8]) -> Option<PublicKey>; }     // 33 or 65 bytes, as older DID documents have them
impl SecretKey { pub fn shared_x(&self, other: &PublicKey) -> Option<[u8; 32]>; }                // ECDH (SEC 1, 3.3.1): the x of the point that both sides reach. None: the keys are on two curves
impl PublicKey { pub fn to_uncompressed(&self) -> [u8; 65]; }                                    // 4, x and y
pub struct PreparedKey;                                         // new(&PublicKey), key(), verify_malleable(digest, signature): a public key with 16 KB of its multiples, for one that signs often. A check takes a third of the time

// ---- password. scrypt, N 16384, r 8, p 1, 64 bytes
pub fn hash_password(password: &[u8], salt: &[u8; 16]) -> String;            // "salthex:hashhex". scrypt's salt is the 32 hex *characters*,
pub fn verify_password(password: &[u8], stored: &str) -> bool;               // not the 16 bytes (pds/src/account-manager/helpers/scrypt.ts)
// An app password's salt is the first 16 bytes of sha256(did), so that it can be looked up by its hash

// ---- token. Shapes and signatures here; whose key, and what a scope allows, is the server's business
pub enum TokenError { Malformed, WrongAlgorithm, BadSignature }
pub fn sign_hs256(key: &HmacKey, header: &Json, claims: &Json) -> String;
pub fn verify_hs256(key: &HmacKey, token: &str) -> Result<(Json, Json), TokenError>;     // header, claims. Doesn't look at the clock
pub struct ServiceToken { .. }                                  // parsed but not verified: header(), claims(), issuer(), to find the key with
pub fn parse_service(token: &str) -> Result<ServiceToken, TokenError>;      // checks the header, and that the claims are an object
impl ServiceToken { pub fn verify(&self, key: &PublicKey) -> Result<(), TokenError>;     // alg has to be the key's curve. Malformed without has_service_claims
    pub fn has_service_claims(&self) -> bool; }                 // iss, aud, exp, lxm and nonce are as in a service token. So a caller can first say that a session token is none
    // crates/token/NOTES.md, "What the caller has to do": the clock, has_type, and whose key it is. After BadSignature, and after WrongAlgorithm, the server looks the DID up afresh once
pub fn sign_service(key: &SecretKey, claims: &Json) -> String;
pub struct Signed { .. }                                        // any other JWT that a key signs, such as an OAuth client's proof. Parsed but not verified: header(), claims()
pub fn parse_signed(token: &str) -> Result<Signed, TokenError>;
impl Signed { pub fn verify(&self, key: &PublicKey) -> Result<(), TokenError>; }         // alg and 64 bytes, either s. typ (has_type), the claims and the clock are the caller's

// ---- space. Permissioned spaces, without I/O: no clock, no random numbers and no network, so the caller brings those. The reference has this in packages/space and packages/star
pub struct Refused { pub code: &'static str, pub message: String }           // one type for whatever is wrong with what a stranger sent. `code` is the reference's for that kind of
    // error, and `message` its words where it has some, for the client: BadJwt, BadJwtType, BadJwtIss, BadJwtSub, BadJwtAudience, BadJwtCnf, BadJwtSignature and JwtExpired (tokens),
    // BadSpaceSignature (requests), InvalidSpaceMac (MACs), InvalidKemKey (key shares), InvalidSpaceRepo and InvalidSpaceMeta (what an archive says), InvalidStar (its frame)

pub struct SpaceRef;                                            // at:space/{did}/{type}/{key}, with nothing behind it, not even a #fragment. Clone, PartialEq
impl SpaceRef { pub fn parse(text: &str) -> Option<SpaceRef>; pub fn as_str(&self) -> &str;
    pub fn did(&self) -> &str; pub fn kind(&self) -> &str; pub fn key(&self) -> &str;                         // the authority, the space's type, its key
    pub fn record(&self, author: &Did, path: &str) -> String; } // the URI of a record in it. path: "collection/rkey"
pub fn host_audience(did: &str) -> String;                      // "{did}#atproto_pds": whom delegation tokens and attestations are for, given the authority's DID

// The set hash of a repo's records, and the commit to it. Records are known by their path, "collection/rkey", as the store's keys are
pub const STATE: usize;                                         // 2048
pub struct SetHash;                                             // Clone, PartialEq: as `state()`. The same for the same records, in whatever order they came
impl SetHash { pub fn empty() -> SetHash; pub fn from_state(state: &[u8]) -> Option<SetHash>; pub fn state(&self) -> [u8; STATE];      // the state is what gets stored. None if it isn't STATE bytes
    pub fn add(&mut self, element: &[u8]); pub fn remove(&mut self, element: &[u8]); pub fn combine(&mut self, other: &SetHash);       // combine: the hash of both sets together
    pub fn change(&mut self, path: &[u8], old: Option<&Cid>, new: Option<&Cid>);     // for one record. A create has no `old`, a delete no `new`
    pub fn digest(&self) -> [u8; 32]; pub fn is_empty(&self) -> bool; }               // is_empty: as SetHash::empty()
pub fn element(path: &[u8], cid: &Cid) -> Vec<u8>;              // what a record is in the set: "collection/rkey/bafyrei.."
pub struct Commit { pub repo: Did, pub space: SpaceRef, pub rev: Tid, pub data: [u8; 32] }     // com.atproto.space.defs#commit, version 1. data: SetHash::digest. Nobody signs it: see the MAC
impl Commit { pub fn to_json(&self) -> Json; }                  // {"ver":1,"repo":..,"space":..,"rev":..,"data":{"$bytes":..}}

// The secret that a syncer and the repo's host share for one request (RFC 9180: DHKEM(P-256, HKDF-SHA256), HKDF-SHA256, export only), and the MAC of an answer with it
pub struct Shared;                                              // 32 bytes, as secret as a key: no Debug, no Clone
pub fn decapsulate(key: &SecretKey, share: &str) -> Result<Shared, Refused>;                    // the host: the account's #atproto_kem key, on P-256, and MacRequest::share
pub fn encapsulate(account: &str, once: &SecretKey) -> Result<(String, Shared), Refused>;       // the syncer: the account's key as a did:key, and a new random P-256 key for each request. The String is the share
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile { Commit, Record }                             // name(self) -> &'static str: "atproto-space-commit" or "atproto-space-record", which is the tag and the covered header
pub struct MacRequest;                                          // share(&self) -> &str
pub fn parse_mac_request(accept_signature: Option<&str>, profile: Profile) -> Result<Option<MacRequest>, Refused>;    // Ok(None): none asks for this profile. A header that came several times: joined with ", "
pub fn commit_headers(commit: &Commit, request: &MacRequest, secret: &Shared) -> [(&'static str, String); 3];         // the covered header, signature-input and signature, in lower case
pub fn record_headers(uri: &str, cid: &Cid, request: &MacRequest, secret: &Shared) -> [(&'static str, String); 3];
pub struct MacAnswer<'a> { pub covered: Option<&'a str>, pub input: Option<&'a str>, pub signature: Option<&'a str> } // those three headers, as a syncer has them
pub fn write_mac_request(profile: Profile, share: &str) -> String;                              // the syncer's Accept-Signature
pub fn check_commit_mac(commit: &Commit, answer: &MacAnswer, share: &str, secret: &Shared) -> Result<(), Refused>;
pub fn check_record_mac(uri: &str, cid: &Cid, answer: &MacAnswer, share: &str, secret: &Shared) -> Result<(), Refused>;

// Tokens. `now` is in milliseconds since 1970, and `id` 16 random bytes, for `jti`
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TokenKind { Delegation, Credential, Attestation }      // name(self) -> &'static str, as the reference's errors have it: "delegation", "credential", "clientAttestation"
pub fn write_delegation(key: &SecretKey, user: &Did, space: &SpaceRef, now: u64, id: &[u8; 16]) -> String;            // good for 60 s, for the space's host
pub fn write_credential(key: &SecretKey, space: &SpaceRef, holder: &str, now: u64, id: &[u8; 16]) -> String;          // good for 600 s. key: the authority's. holder: a did:key on P-256 (is_p256_key)
pub fn write_attestation(key: &SecretKey, client: &str, audience: &str, name: Option<&str>, now: u64, id: &[u8; 16]) -> String;   // what an app does, for tests. name: the key's `kid`
pub struct SpaceToken;                                          // parsed and not verified. Clone
pub fn parse_token(kind: TokenKind, text: &str) -> Result<SpaceToken, Refused>;                 // its shape, and that it has all claims that its kind needs
impl SpaceToken { pub fn issuer(&self) -> &str; pub fn subject(&self) -> &str;                  // iss (any text yet) and sub: the space, or for an attestation the client's id again
    pub fn id(&self) -> &str;                                   // jti, never empty. Delegations and attestations are good once: remember issuer and id until `expires`, after `verify` has said Ok
    pub fn expires(&self) -> u64;                               // in milliseconds, with the tolerance for clocks: from then on `check` refuses it
    pub fn holder(&self) -> &str;                               // cnf.kid of a credential, a DID. "" for the others
    pub fn key_name(&self) -> Option<&str>;                     // the header's `kid`. For an attestation it names one of the client's keys, and is None if it names none
    pub fn check(&self, now: u64, audience: Option<&str>, subject: Option<&str>) -> Result<(), Refused>;      // the clock, and `aud` and `sub` if given. An attestation's `aud` may be a list
    pub fn verify(&self, key: &PublicKey) -> Result<(), Refused>; }                             // strict: 64 bytes, low s, and `alg` is the key's own. An attestation may have either s. After an Err fetch the key again, once
    // Not in here, since it takes a DID document or a table: that a credential's issuer is the space's DID (SpaceRef::did), a delegation's audience host_audience(space.did()) and its issuer
    // a DID; whether a credential was revoked, by space and id; whether an id came before; whose key it is

// The signature of a request that comes with a space credential (RFC 9421): it covers `authorization` and `atproto-space-audience`
pub struct UseHeaders<'a> { pub authorization: Option<&'a str>, pub audience: Option<&'a str>, pub input: Option<&'a str>, pub signature: Option<&'a str> }
    // Authorization, Atproto-Space-Audience, Signature-Input and Signature, as they came, the last two joined with ", " if there are several
pub fn check_use(headers: &UseHeaders, holder: &str) -> Result<(), Refused>;                    // holder: SpaceToken::holder. Says nothing of whether the audience is the right DID
pub fn sign_use(key: &SecretKey, authorization: &str, audience: &str) -> Option<[(&'static str, String); 4]>;         // what a syncer does. None if the key isn't on P-256
pub fn is_p256_key(text: &str) -> bool;                         // a did:key on P-256, which a credential's holder has to be

// STAR archives (dasl.ing/star.html). A writer appends to `out`, so that an answer can be sent in pieces. A reader takes a stranger's bytes in pieces of any size: `push` some, call `next`
// until it says More, and `end` after the last. It keeps no more than one key and one value, within the limits, and what was pushed and not read yet. After an Err it always gives that Err
pub struct StarLimits { pub meta: usize, pub key: usize, pub value: usize }
pub const REPO_LIMITS: StarLimits;                              // 64 KiB, 4 KiB and 1 MiB (the most that a record may have in a space). META_LIMITS: the same
pub fn write_star(meta: &[u8], out: &mut Vec<u8>); pub fn write_pair(key: &[u8], value: &[u8], out: &mut Vec<u8>); pub fn write_star_end(out: &mut Vec<u8>);        // meta: a map in canonical CBOR, with a $type
pub struct StarReader;                                          // new(limits), push(&mut self, &[u8]), end(&mut self), next(&mut self) -> Result<StarStep, Refused>
pub enum StarStep { More, Meta(Value), Pair { key: Vec<u8>, value: Vec<u8> }, End }
pub struct RepoWriter;                                          // new(commit: &Commit, out: &mut Vec<u8>) -> RepoWriter; finish(self, out)
impl RepoWriter { pub fn record(&mut self, path: &[u8], record: &[u8], out: &mut Vec<u8>) -> bool; }                  // in the order of the paths' bytes. false, and nothing written: this one isn't
pub struct RepoReader;                                          // new(), push, end and next as above
pub enum RepoStep { More, Commit(Commit), Record { path: Vec<u8>, cid: Cid, record: Vec<u8> }, End(SetHash) }
    // Each path is a collection and a key, each record a map in canonical CBOR, as deep as Limits::RECORD allows, and they come in order. **Nobody vouches for them before End**: only that says that they are
    // all of the commit's. The commit itself has no signature, so whose it is and for which space is for the caller to look at. End brings the set hash, to be stored
pub struct SpaceWriter { pub did: Did, pub rev: Tid, pub data: Vec<u8>, pub space_rev: Tid }
pub struct MetaWriter;                                          // new(space: &SpaceRef, policy: &Value, out) -> MetaWriter; finish(self, out)
impl MetaWriter { pub fn state(&mut self, key: &str, value: &Value, out: &mut Vec<u8>) -> bool;  // first all of the policy's state, then all writers, each in the order of its keys' bytes
    pub fn writer(&mut self, writer: &SpaceWriter, out: &mut Vec<u8>) -> bool; }                // false, and nothing written: out of order, or `value` isn't a map
pub struct MetaReader;                                          // new(), push, end and next as above
pub enum MetaStep { More, Space(SpaceRef), Policy(Value), State { key: String, value: Value }, Writer(SpaceWriter), End }     // in this order. What a policy and its state have to be is the caller's

// ---- gzip
pub struct Compressor;                                          // tables and buffers, about 200 KB, kept between answers. One for each thread
impl Compressor {
    pub fn new() -> Compressor;
    pub fn gzip(&mut self, bytes: &[u8], out: &mut Vec<u8>);    // appends one member. No level: it goes by the length
    pub fn part(&mut self, stream: &mut Stream, bytes: &[u8], last: bool, out: &mut Vec<u8>);   // the same for an answer that is streamed (a CAR)
}
pub struct Stream;                                              // new(). One for each such answer, 12 bytes
pub enum InflateError { TooLarge, Invalid(&'static str) }       // 413, and 400 with zlib's words, which the reference returns: "incorrect data check"
pub fn gunzip(bytes: &[u8], limit: usize) -> Result<Vec<u8>, InflateError>;    // Content-Encoding: gzip. Several members, as node reads them,
                                                                // but no more than 64 and one for each KB of the body: "too many members"
pub fn inflate(bytes: &[u8], limit: usize) -> Result<Vec<u8>, InflateError>;   // Content-Encoding: deflate, which is the zlib format, not raw deflate
pub fn inflate_raw(bytes: &[u8], limit: usize) -> Result<Vec<u8>, InflateError>;     // raw deflate, for a ZIP's entries. What follows the stream is ignored
// Nobody compresses an answer that has a secret in it: its length can give the secret away (BREACH)
pub fn compressed_bound(limit: usize) -> usize;                 // what http's Admit::Body { max } should allow for an encoded body

// ---- store. The only way in is a Batch, which happens entirely or not at all. What this leaves open is settled in crates/store/DESIGN.md,
// "Where INTERFACES.md leaves a choice", which counts as part of this file
pub struct Store;
pub struct Options { .. }                                       // new() has the defaults. Its fields are public: crates/store/src/options.rt says what each does
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position(pub u64);                                   // the firehose's `seq`: strictly increasing, gaps are normal,
                                                                // from 2^32 (so CBOR always writes it as 0x1b + 8 bytes) to below 2^53 (JavaScript)
pub struct Change { pub key: Vec<u8>, pub record: Option<(Cid, Vec<u8>)> }   // None deletes. A key can be here with the record that it has already.
    // Then its Record::rev becomes the commit's
pub struct Commit { pub account: u32, pub cid: Cid, pub prev: Option<Cid>, pub rev: Tid, pub data: Cid,   // cid of the commit block, data: the MST's root
    pub commit_block: Vec<u8>, pub changes: Vec<Change>, pub new_nodes: Vec<(Cid, Vec<u8>)> }
pub struct Event { pub account: u32, pub bytes: Vec<u8>, pub seq_at: usize, pub time_ms: u64 }     // account: 0 for none. Once a batch deletes an account,
    // consumers see none of its earlier events, only those of that batch: its #account with status deleted (pds/src/sequencer/sequencer.ts:231)
    // bytes: the whole WebSocket payload (header and body). The store writes the event's Position, big-endian, into
    // bytes[seq_at..seq_at + 8] before it checksums, and refuses the batch if bytes[seq_at - 1] isn't 0x1b. Consumers get these bytes unchanged
pub struct Batch {                                              // Batch::empty()
    pub expect: Vec<(u32, Vec<u8>, Version)>,                   // owner, key, and the version of the View in which the caller read that row: it hasn't been
                                                                // written since. So a handle is still free, a refresh token still unused. submit never reads the disk for it
    pub accounts: Vec<(u32, String)>,                           // new accounts: a number from reserve_account, and the DID
    pub commits: Vec<Commit>,
    pub meta: Vec<(u32, Vec<u8>, Option<Vec<u8>>)>,             // owner (an account, or 0 for the server itself), key, value. None deletes
    pub deletions: Vec<u32>,                                    // accounts whose data goes for good
    pub events: Vec<Event>,                                     // in the order that consumers see
}
pub enum SubmitError { Conflict, Malformed, Full, NotYet, Closed }   // Conflict: an `expect` or a commit's `prev` no longer holds, or a DID or number is taken:
                                                                // read again and retry. Malformed: also over 32 MB. Full: the disk is full, or too much waits for it
                                                                // NotYet: the log's next file is still being made, usually for a fraction of a second. Ask again
    // Conflict too for anything of an account that is gone (a commit, row, event, expect or deletion): a deletion won the race, and the rerun finds no
    // account. In the batch that deletes an account its events are fine, its commits and rows are Malformed. Malformed: a number that was never reserved
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reads { Cached, Wait }                                 // Cached: give Cold instead of waiting for the disk (preadv2 with RWF_NOWAIT)
pub enum ReadError { Cold, Failed }
pub struct Record { pub cid: Cid, pub rev: Tid, pub bytes: Vec<u8> }         // rev: of the commit that wrote it
pub struct Head { pub commit: Cid, pub rev: Tid, pub data: Cid }
impl Store {
    pub fn open(directory: &Path, options: &Options) -> io::Result<Store>;                    // recovers
    pub fn submit(&self, batch: Batch) -> Result<Ticket, SubmitError>;                        // checks and applies in memory, joins the next group
    pub fn load(&self, account: u32, head: Head) -> Result<Load, Refused>;                    // a whole repository, of any size, which one batch makes the account's at the end: see Load
    pub fn close(&self) -> io::Result<()>;                                                     // a clean stop: takes no more batches, waits for the last group,
        // calls everybody who waits, and marks the store as stopped cleanly. Everything after it is Closed. Dropping a Store does the same, without the answer
    pub fn when_durable(&self, ticket: Ticket, done: Box<dyn FnOnce(io::Result<()>) + Send>); // called on the sync thread: do little there
    pub fn now(&self) -> Ticket;                                                               // of everything submitted so far, by anybody
    pub fn on_events(&self, wake: Box<dyn Fn() + Send + Sync>);                               // after each group with events is durable
    pub fn on_rows(&self, beginnings: &[&[u8]], wake: Box<dyn Fn() + Send + Sync>);           // after each batch that gives a value to a row of the server's own (owner 0) whose key begins so
    pub fn reserve_account(&self) -> u32;
    pub fn account(&self, did: &str) -> Option<u32>;
    pub fn accounts_after(&self, account: Option<u32>, limit: usize) -> Vec<(u32, String)>;
    pub fn view(&self, owner: u32, reads: Reads) -> Option<View>;                             // None: no such account. 0: the server's own rows
    pub fn events_after(&self, position: Position, max_bytes: usize, reads: Reads) -> Result<Events, ReadError>;
        // durable ones only. Recent ones are shared and in memory; a consumer that is far behind gets Cold and is read for on a worker.
        // Events { events: Vec<(Position, Arc<Vec<u8>>)>, gap: Gap, next: Position }. Gap::Forgotten: some behind `position` were forgotten before the
        // consumer came to them, so it may have missed something. Gap::Lost: some just in front of `events`, or of `next`, can't be read any more, which takes a
        // damaged disk and five minutes of ReadError::Failed. Else Gap::None. The next call goes on from `next`, also if there are no events now: it may be further on.
        // Cold also comes if thousands of events of deleted accounts are in front of the next one
    pub fn last_event(&self) -> Option<Position>;               // durable. Beyond it, but not in front of log_start: FutureCursor
    pub fn log_start(&self) -> Position;                        // where the log began when the store was made. In front of it, but for 0: from before the host lost its data
    pub fn first_event_since(&self, time_ms: u64) -> Option<Position>;                        // before it: OutdatedCursor. May be one of a deleted account
    pub fn most_fences(&self) -> u64;                           // so much of its open files may one account have in memory. For whoever writes to ask for, as the store takes whatever comes
    pub fn figures(&self) -> Figures;                           // { durable, end, tail }: how far the log is on the disk, how far it goes, and the memory of what is in no account's file yet
}
pub enum Refused { Store(SubmitError), Changed, Disk(io::Error) }   // Changed: a row that is watched changed, so begin_rows and what follows on it have to come again
pub struct Load;                                                // the account's next files. Whoever drops it before submit leaves no trace. One at a time for each account
impl Load {                                                     // in this order. store/DESIGN.md, "A repository that comes as a whole", says what may happen meanwhile
    pub fn block(&mut self, cid: &Cid, bytes: &[u8]) -> io::Result<()>;                       // the commit, then the nodes in preorder
    pub fn begin_kind(&mut self, beginning: &[u8], value: &[u8]) -> io::Result<()>;           // rows that come with the records: all whose keys begin so, old ones go. They have one value
    pub fn row(&mut self, beginning: &[u8], rest: &[u8]) -> io::Result<()>;                   // one of them, in any order
    pub fn record(&mut self, key: &[u8], cid: &Cid, bytes: &[u8]) -> io::Result<u64>;         // in the order of the keys. Where it stands
    pub fn again(&mut self, key: &[u8], cid: &Cid, bytes: &[u8], at: u64) -> io::Result<()>;  // another key of the one that stands there
    pub fn read(&self, at: u64, length: usize) -> io::Result<Vec<u8>>;                        // of what was written so far: at a block's place its CID, and then the block
    pub fn begin(&self) -> u64;  pub fn end(&self) -> u64;                                    // where the commit stands with its length in front, and where the next block will
    pub fn size(&self) -> u64;  pub fn length(&self) -> u64;                                  // what all of it takes on the disk so far, about; and how long the account's new files are
    pub fn fences(&self) -> u64;                                                              // what these will take in memory while they are open. See Store::most_fences
    pub fn end_base(&mut self, room: usize) -> io::Result<bool>;                              // some more of the tables. true: that is all, here and below
    pub fn begin_rows(&mut self, uses: Option<(&[u8], &[u8])>) -> Result<View, Refused>;      // the account as it is now. uses: see Old::is_used
    pub fn rows(&mut self, room: usize, change: &mut dyn FnMut(Old) -> Option<Vec<u8>>) -> io::Result<bool>;    // asks for each other row of the account what becomes of it. None: it goes
    pub fn settle(&mut self) -> io::Result<()>;                                               // waits until the disk has it. submit does that too, if nobody has
    pub fn submit(&mut self, batch: Batch, watched: &[&[u8]]) -> Result<Ticket, Refused>;     // the batch has the commit, without changes and nodes. watched: beginnings of rows. It waits for no backup
}
pub struct Old<'a> { pub key: &'a [u8], pub value: Vec<u8>, pub is_used: bool }               // is_used: with uses = (f, x), a row f… has one x…\0 that goes on as it does
// For backups (crates/store/src/ship.rt, jump.rt). `Store::shipping()` gives a Shipping, which reads the log group by group and has the names of files that never change
pub trait Copier { fn may_begin(&self) -> bool; fn begin(&self, paths: &[String]); fn is_there(&self, paths: &[String]) -> bool; fn deleted(&self, end: Position); }   // Options::copier. The store
    // tells it of an account's new files before the log names them. Its housekeeper waits for a while until they are there, and a Load doesn't. He does nothing at all before `may_begin`. No two files ever have one path
pub fn jump(folder: &Path, options: &Options, to: u64) -> io::Result<(u64, u64)>;              // for a store that nobody has open: its log ends at the first, and goes on at the second
pub fn landing(to: u64) -> Option<u64>; pub fn settle(folder: &Path, to: u64) -> io::Result<bool>;   // where a jump to there goes on; and after one that may have been cut off: whether it is whole. If not, nothing of it is left
impl View {                                                     // one owner, in one state, whatever is committed, compacted or deleted meanwhile
    pub fn version(&self) -> Version;
    pub fn size(&self) -> Result<u64, ReadError>;               // how many bytes the account has on the disk, about. What was deleted counts until its files are written anew
    pub fn fences(&self) -> Result<u64, ReadError>;             // what its files have in memory while they are open
    pub fn head(&self) -> Option<Head>;                         // always in memory
    pub fn record(&self, key: &[u8]) -> Result<Option<Record>, ReadError>;
    pub fn list(&self, prefix: &[u8], after: Option<&[u8]>, limit: usize, bytes: usize, reverse: bool) -> Result<Listed, ReadError>;
        // Listed { records: Vec<(Vec<u8>, Record)>, is_full: bool }. It ends with the record that reaches `limit` or `bytes`, so one of any size is there
        // if there is any. is_full: it ended because of a limit, so there may be more
    pub fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>, ReadError>;                     // for the public getBlocks: never one that a commit has removed
    pub fn has_block(&self, cid: &Cid) -> Result<bool, ReadError>;                            // whether `block` would find one, without reading a record
    pub fn blocks(&self) -> ViewBlocks<'_>;                     // implements mst::Blocks. For walks from the root, so it needn't check that a block is still in use
    pub fn nodes(&self) -> Nodes;                               // the same, and much faster for one walk through all of the tree, along the files. Has the view with it: Nodes::view
    pub fn export(&self, since: Option<Tid>) -> Export;         // next(&mut self, room: usize, reads: Reads) -> Result<Option<Vec<u8>>, ReadError>,
        // a CAR. With `since`: every block of the repo as it is now that came in after it, and perhaps a record that was written again
        // unchanged (the reference leaves that out; the receiver has it already). `reads` for each call, not the View's: after Cold, a worker calls it again with Wait, and it goes on where it was
    pub fn meta(&self, key: &[u8]) -> Result<Option<Vec<u8>>, ReadError>;
    pub fn scan_meta(&self, prefix: &[u8], after: Option<&[u8]>, limit: usize) -> Result<Vec<(Vec<u8>, Vec<u8>)>, ReadError>;
    pub fn scan_rows(&self, prefix: &[u8], after: Option<&[u8]>, limit: usize, bytes: usize, reverse: bool) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, bool), ReadError>;
        // the same with the bounds and the direction of `list`, for rows that may be long. The flag is `Listed::is_full`
}
// How a handler uses this: it runs on the event loop with Reads::Cached. If anything says Cold, it has submitted nothing yet, so it is run again
// from the start on a worker thread with Reads::Wait. The event loop therefore never waits for a disk, and a warm request never changes threads.
// Reads see a batch from submit on. The answer to its writer, and the firehose, wait until it is durable, and so does every other answer to a
// POST and to a GET under com.atproto.sync (`now`). So another reader can see a write that a power cut then undoes, as with SQLite's NORMAL;
// what it can't see is one that a relay was told of, or that a client was told is done, and that then vanished.
// After a failed sync the store is closed, and the server exits: memory is then ahead of the disk, and nobody may read it.

// ---- repo
pub enum Write { Create { key: Vec<u8>, record: Vec<u8> }, Update { key: Vec<u8>, record: Vec<u8> }, Delete { key: Vec<u8> } }   // canonical CBOR
pub enum Action { Create, Update, Delete }
pub struct Op { pub action: Action, pub key: Vec<u8>, pub cid: Option<Cid>, pub prev: Option<Cid> }
pub struct Applied { pub commit: Commit, pub ops: Vec<Op>, pub since: Option<Tid>, pub prev_data: Option<Cid>,
    pub cids: Vec<Option<Cid>>,                                 // one for each write as given (None: a delete), for the server's answer
    pub car: Vec<u8> }                                          // the event's CAR, finished: the commit, the records written, and the covering proof of every key written
// ops and commit.changes are net: one for each key, from the last commit's value to this one's, in the order in which the keys first appear. A key that ends
// as it began has no op, but its proof stays in the CAR, and the commit happens all the same (new rev, maybe no ops). Relays
// refuse a frame with one path twice, or with an op that changes nothing. cocoon does the same (allow.yaml, one-op-per-path)
pub fn apply<B: Blocks>(account: u32, did: &Did, head: Option<&Head>, blocks: &B, writes: Vec<Write>, key: &SecretKey, rev: Tid)
    -> Result<Applied, RepoError>;                              // RepoError names the write that is wrong: missing, or already there
pub fn commit_event(did: &Did, applied: &Applied, time: &Datetime, time_ms: u64) -> Event;
pub fn sync_event(did: &Did, commit: &Commit, time: &Datetime, time_ms: u64) -> Event;
// A new account's events are, in this order, #identity, #account, #commit, #sync (pds/src/sequencer/sequencer.ts:203)

pub const MAX_SLICE: usize;                                     // 2,000,000: the most bytes that an event's CAR may have, headers included. `apply` refuses a commit with more

// ---- oauth (Rust dialect)
pub struct Jwk { pub key: PublicKey, pub thumbprint: String }   // Jwk::read(&Json) -> Option<Jwk>: a public P-256 key on its curve, and RFC 7638's name for it
pub struct Nonces { .. }                                        // new(key), next(now) to give out, minute_of(nonce, now) -> Option<u64>, is_past(minute, now)
pub struct Wanted<'a> { pub method: &'a str, pub url: &'a str, pub token: Option<&'a str>, pub key: Option<&'a str>, pub now: u64 }
pub struct Proof { pub thumbprint: String, pub mark: [u8; 16], pub minute: u64 }
pub enum Bad { Invalid(&'static str), Nonce(&'static str), OtherKey }
pub fn check_proof(proof: &str, wanted: &Wanted, nonces: &Nonces) -> Result<Proof, Bad>;
pub fn check_proof_with(proof, wanted, nonces, verify: impl FnOnce(&Signed, &Jwk) -> Result<(), TokenError>) -> Result<Proof, Bad>;    // for an app that signs one request after another (PreparedKey)
    // says nothing about whether the proof was used before: the caller refuses one whose mark was there, until Nonces::is_past(minute, now)
pub enum Known { Local(Client), At(String) }                    // Known::read(client_id) -> Result<Known, &'static str>: an app on the user's own machine, or the URL to fetch
pub struct Client { pub id: String, pub redirects: Vec<String>, .. }   // Client::read(id, &metadata) -> Result<Client, String>; declares(scope), size()
pub enum Scope { .. }                                           // Scope::read(&str) -> Option<Scope>, by the reference's grammar. None: nobody knows it
pub struct Params { .. }                                        // Params::read(&Json) -> Result<Params, Refusal>; check(&Client, key, id) -> Result<Request, Refusal>
pub struct Request { .. }                                       // seal(&HmacKey) -> Option<String>: the request_uri. Request::open(uri, client_id, &HmacKey, lives, now) -> Option<Request>; back(issuer, &[(name, value)]) -> String: where the browser goes with the answer
pub struct Code { .. }                                          // Code::of(request, did, &HmacKey), text(), read(text), is_by(did, &key): the same code for the same request and account, always
pub struct Refresh { pub account: u32, pub grant: [u8; 8], pub count: u32 }   // text(&HmacKey) and Refresh::read(text, &key)
pub struct Access { .. }                                        // text(issuer, audience, &key) and Access::read(text, &key): what the token says, not whether it is still good
pub struct Exchange { pub client: String, pub given: Given }    // Exchange::read(&Json) -> Result<Exchange, Refusal>: what comes to the token endpoint, for a code or for a refresh token
pub fn is_answer(challenge: &str, verifier: &str) -> bool;      // PKCE, S256
pub fn read_form(text: &[u8]) -> Result<Json, &'static str>;          // as the JSON object that could have been sent instead. No field twice
pub struct Html(String);                                        // text(&str) escapes; raw(&'static str) doesn't, so nothing that came from outside gets around it
pub fn powers(scope: &str, names: &Names) -> Vec<Power>;        // what an app may do, in words, the grave ones first. names: who reads it, and which of the DIDs in it have an account here
pub enum Need<'a> { Write { action: Action, collection: &'a str }, Blob { mime: &'a str }, Rpc { method: &'a str, service: &'a str }, Account { part: Part, manages: bool }, Identity { is_all: bool },
    Space { space: SpaceTarget<'a>, action: SpaceAction<'a> } }
    // what a request needs of an app. scope(): the scope that allows it and no more, as the reference spells it
pub struct SpaceTarget<'a> { pub kind: &'a str, pub authority: &'a str, pub key: &'a str }                                            // `*` where a request is about all: listSpaces without a filter
pub enum SpaceAction<'a> { ReadSelf, Read, Create(&'a str), Update(&'a str), Delete(&'a str), Manage(Manage) }                       // the text: a collection, or `*` for all
pub enum Manage { Create, Update, Delete }                      // the space itself
pub struct Permissions(..);                                     // Permissions::read(scope), allow(&Need) -> bool

// ---- http (Rust dialect)
pub struct Head { pub method: Method, pub target: String, pub path: String, pub query: Vec<(String, String)>, pub headers: Headers, pub peer: SocketAddr,
    pub client: Option<IpAddr>, pub upgrades: bool, pub note: OnceLock<String> }
    // client: who the visitor is, for all limits: the peer, or whom `client_header` names. An IPv6 address stands for its /64. None if the proxy names nobody
    // target: exactly as sent, since //xrpc, %2F and a last slash matter
    // note: empty until `admit` puts something in, for the `handle` or `too_large` of this very request. http only counts its bytes. A request may also end without either: its
    // client leaves, its body doesn't come or isn't one, or there is no memory for it. So whatever `admit` has used up for it may be gone, and the client can't tell
pub enum Admit { Body { max: usize }, Stream, Answer(Response), Refuse { max: usize, response: Response } }     // decided before a body is read. Stream: the handler pulls it (blobs)
    // Refuse: an answer in place of `Body { max }`. A client that looks for it only when it has sent all has as long for that as if the body were wanted. After `Answer` it has 30 s
pub struct Request { pub head: Head, pub body: RequestBody }
pub struct Response { pub status: u16, pub headers: Headers, pub body: Body }
pub enum Body { Empty, Bytes(Vec<u8>), Shared(Arc<Vec<u8>>), File { file: OwnedFd, offset: u64, length: u64 }, Stream(Box<dyn Source + Send>) }
pub trait Handler: Send + Sync { fn admit(&self, head: &Head) -> Admit; fn handle(&self, request: Request, reply: Reply); fn too_large(&self, head: &Head) -> Response { .. } }
    // `admit` runs on an event loop, once, when the head is here. too_large: the answer to a body over `max`, which may show only while it comes
impl Reply { pub fn answer(self, response: Response); pub fn upgrade(self, source: Box<dyn Source + Send>); }   // from any thread, now or later
pub enum Next { Data(Arc<Vec<u8>>), Wait, End }
impl Body { pub fn gather(self, most: usize, done: Box<dyn FnOnce(Result<Vec<u8>, ClientError>) + Send>); }   // the whole body, once. `done` may run on an event loop, so it never waits; the caller bounds how many gather at a time
pub trait Source { fn start(&mut self, waker: Waker); fn next(&mut self, room: usize) -> Next; fn failure(&self) -> ClientError { ClientError::Broken }
    fn held(&self) -> usize { 0 }                               // how much it keeps for this reader. It counts for the connection's memory
    fn too_slow(&mut self) -> bool { false }                    // for a WebSocket whose reader is too slow: whether there is a last message to say so
    fn close(&mut self) -> (u16, String) { .. } }               // the code and the reason of a WebSocket's end
    // pulled when the socket has room; after Wait, not again until waker.wake(). For a WebSocket each Data is one binary message.
    // So a firehose consumer is a cursor in the log, and a frame is shared by all its readers
pub fn serve<H: Handler>(listener: TcpListener, handler: Arc<H>, options: &ServerOptions) -> io::Result<()>;
pub struct ServerOptions { .. }                                 // new() has the defaults. crates/http/src/options.rt says what each field does, and crates/http/DESIGN.md what a client sees of it
    // connections: of all loops together. client_connections and client_memory: of one client in one loop. client_header: the header in which the proxy in front names the client
    // least_per_second: the pace with which a request or an answer keeps its place when places run out. Whoever is slower goes for a new client then. So a handler that takes a body
    // as a stream can see it break off for that too, as for a client that leaves. While places are short each answer says `Connection: close`, whatever the handler gave
    // send_buffer, receive_buffer: what the kernel keeps for a connection. ClientOptions has them too
pub fn most_descriptors() -> Option<u64>;                       // how many the process may have
pub struct ClientLimits { pub head_ms: u64, pub pause_ms: u64, pub whole_ms: Option<u64>, pub gather: Option<usize> }
    // head and pause: what the proxy takes and gives. whole: from send to the last byte of the answer, whoever is slow, also the one who asked us
impl Client {                                                   // always to the egress proxy on loopback, with an absolute https:// target
    pub fn new(proxy: SocketAddr, options: &ClientOptions) -> Client;
    pub fn send(&self, request: ClientRequest, limits: ClientLimits, done: Box<dyn FnOnce(Result<Response, ClientError>) + Send>);   // may answer with Body::Stream
}

```

`Reply` is what lets an answer wait for its group to be durable without a thread waiting with it.

No callback may drop the last `Store`: dropping it waits for the thread that the callback runs on.

In the server an app that somebody has let in by OAuth is `Who::App`. A method takes one only if it is in the list of `crates/server/src/oauth/access.rt`, and a handler whose rule there is `Handler` has to call
`turn.who.ask(&Need::..)` itself.
