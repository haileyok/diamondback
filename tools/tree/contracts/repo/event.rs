use crate::batch::{applied_data, are_ops};

/// The event as the store gives it out, with its number in the eight bytes that were left for it.
fn with_seq(seq: i64, it: &Event) -> Vec<u8> {
    let mut bytes = it.bytes.clone();
    bytes[it.seq_at..it.seq_at + 8].copy_from_slice(&seq.to_be_bytes());
    bytes
}

/// `HasRoomAt`: the head of a number of eight bytes, and those.
fn has_room_at(it: &Event) -> bool {
    it.seq_at >= 1 && it.bytes[it.seq_at - 1] == 0x1b && it.seq_at + 8 <= it.bytes.len()
}

/// `IsSeq`: the least, the most that is a number of CBOR's that we read, and one between them.
const SEQS: [i64; 3] = [1 << 32, 0x0123_4567_89ab_cdef, i64::MAX];

pub fn commit_event(did: &Did, applied: &Applied, time: &Datetime, time_ms: u64) -> Event {
    let result = commit_event_itself(did, applied, time, time_ms);
    spec::clause("event::commit_event", || {
        let it = applied_data(applied);
        let commit = spec::Commit { did: did.as_str().into(), rev: it.rev.clone(), root: it.root };
        spec::signature_in(&commit, &it.block).filter(|_| spec::cid_of(&it.block) == it.cid)?;
        spec::blocks_in(it.cid, &it.car)?;
        if !are_ops(&applied.ops) || it.since.is_some() != it.prev_root.is_some() {
            return None;
        }
        let before = it.since.clone().zip(it.prev_root);
        Some(SEQS.iter().all(|&seq| with_seq(seq, &result) == spec::commit_event(seq, time.as_str(), before.clone(), did.as_str(), &it)))
    });
    spec::clause("event::commit_event room", || Some(has_room_at(&result)));
    spec::clause("event::commit_event same", || Some(result.account == applied.commit.account && result.time_ms == time_ms));
    result
}

pub fn sync_event(did: &Did, commit: &Commit, time: &Datetime, time_ms: u64) -> Event {
    let result = sync_event_itself(did, commit, time, time_ms);
    spec::clause("event::sync_event", || {
        let rev = commit.rev.to_text();
        let it = spec::Commit { did: did.as_str().into(), rev: rev.clone(), root: commit.data };
        spec::signature_in(&it, &commit.commit_block).filter(|_| spec::cid_of(&commit.commit_block) == commit.cid)?;
        let block = (commit.cid, commit.commit_block.clone());
        Some(SEQS.iter().all(|&seq| with_seq(seq, &result) == spec::sync_event(seq, time.as_str(), did.as_str(), &rev, &block)))
    });
    spec::clause("event::sync_event room", || Some(has_room_at(&result)));
    spec::clause("event::sync_event same", || Some(result.account == commit.account && result.time_ms == time_ms));
    result
}

fn start(kind: &str, members: usize, did: &Did, room: usize) -> Vec<u8> {
    let result = start_itself(kind, members, did, room);
    spec::clause("event::start", || Some(result == spec::message_start(kind, members)));
    result
}

fn text_string(text: &str) -> Vec<u8> {
    spec::encoded(&cbor::Value::Text(text.into()))
}

fn write_member(name: &str, text: &str, out: &mut Vec<u8>) {
    let old = if spec::on() { out.clone() } else { Vec::new() };
    write_member_itself(name, text, out);
    spec::clause("event::write_member", || Some(*out == [old, text_string(name), text_string(text)].concat()));
}

fn write_seq(out: &mut Vec<u8>) -> usize {
    let old = if spec::on() { out.clone() } else { Vec::new() };
    let result = write_seq_itself(out);
    spec::clause("event::write_seq", || Some(*out == [old, text_string("seq"), spec::encoded(&cbor::Value::Int(1 << 32))].concat()));
    spec::clause("event::write_seq at", || Some(result + 8 == out.len()));
    result
}

fn write_op(op: &Op, out: &mut Vec<u8>) {
    let old = if spec::on() { out.clone() } else { Vec::new() };
    write_op_itself(op, out);
    spec::clause("event::write_op", || {
        let it = spec::Op { key: op.key.clone(), prev: op.prev, cid: op.cid };
        are_ops(std::slice::from_ref(op)).then(|| *out == [old, spec::encoded(&spec::op_value(&it))].concat())
    });
}
