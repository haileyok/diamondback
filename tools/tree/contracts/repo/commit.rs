pub fn sign_commit(did: &Did, rev: Tid, data: Cid, key: &SecretKey) -> (Cid, Vec<u8>) {
    let result = sign_commit_itself(did, rev, data, key);
    spec::clause("commit::sign_commit", || {
        let it = spec::Commit { did: did.as_str().into(), rev: rev.to_text(), root: data };
        Some(spec::is_signed(&it, &key.public(), result.0, &result.1))
    });
    result
}

fn commit_block(did: &Did, rev: &str, data: &Cid, signature: Option<&[u8; 64]>) -> Vec<u8> {
    let result = commit_block_itself(did, rev, data, signature);
    spec::clause("commit::commit_block", || {
        let it = spec::Commit { did: did.as_str().into(), rev: rev.into(), root: *data };
        let block = signature.map_or_else(|| spec::unsigned_block(&it), |signature| spec::commit_block(&it, signature));
        Some(result == block)
    });
    result
}
